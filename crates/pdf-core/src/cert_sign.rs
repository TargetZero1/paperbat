//! Certificate-based digital signatures (`adbe.pkcs7.detached`) in pure Rust.
//!
//! The signature is appended as an incremental update, so the original bytes, and any signature
//! already present in them, stay untouched.

use crate::edit_in_place::{encode_winansi_bytes, page_rotation, resolve_obj};
use crate::page::{displayed_size, displayed_to_user};
use crate::sign::{
    NormalizedRect, SignatureCertInfo, certificate_info, certificate_public_key, der_children,
    embed_rgba_image, inspect_signatures_bytes, parse_der_one,
};
use crate::{PdfError, Result};
use lopdf::{
    Dictionary, Document, IncrementalDocument, Object, ObjectId, Stream, StringFormat,
    content::{Content, Operation},
    dictionary,
};
use p12_keystore::{
    Certificate, KeyStore, KeyStoreEntry, Pkcs12Archive, PrivateKey as P12PrivateKey,
    PrivateKeyChain,
};
use pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey};
use rsa::signature::{RandomizedSigner, SignatureEncoding, Signer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha384};
use std::collections::HashSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const OID_DATA: &str = "1.2.840.113549.1.7.1";
const OID_SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
const OID_CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
const OID_MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
const OID_SIGNING_TIME: &str = "1.2.840.113549.1.9.5";
const OID_SIGNING_CERT_V2: &str = "1.2.840.113549.1.9.16.2.47";
const OID_SHA256: &str = "2.16.840.1.101.3.4.2.1";
const OID_SHA384: &str = "2.16.840.1.101.3.4.2.2";
const OID_RSA: &str = "1.2.840.113549.1.1.1";
const OID_SHA256_RSA: &str = "1.2.840.113549.1.1.11";
const OID_ECDSA_SHA256: &str = "1.2.840.10045.4.3.2";
const OID_ECDSA_SHA384: &str = "1.2.840.10045.4.3.3";

/// Shortest password accepted for a newly created digital ID.
pub const MIN_ID_PASSWORD_CHARS: usize = 6;

fn invalid(msg: impl Into<String>) -> PdfError {
    PdfError::InvalidInput(msg.into())
}

// ---------------------------------------------------------------------------
// DER writer
// ---------------------------------------------------------------------------

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let be = len.to_be_bytes();
        let skip = be.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (be.len() - skip) as u8);
        out.extend_from_slice(&be[skip..]);
    }
    out.extend_from_slice(content);
    out
}

fn seq(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x30, &parts.concat())
}

/// DER `SET OF`: elements are ordered by their encoding.
fn set_of(mut parts: Vec<Vec<u8>>) -> Vec<u8> {
    parts.sort();
    tlv(0x31, &parts.concat())
}

fn oid(dotted: &str) -> Vec<u8> {
    let nums: Vec<u64> = dotted.split('.').filter_map(|p| p.parse().ok()).collect();
    let mut body = vec![(nums[0] * 40 + nums[1]) as u8];
    for &n in &nums[2..] {
        let mut chunk = vec![(n & 0x7F) as u8];
        let mut rest = n >> 7;
        while rest > 0 {
            chunk.push((rest & 0x7F) as u8 | 0x80);
            rest >>= 7;
        }
        chunk.reverse();
        body.extend(chunk);
    }
    tlv(0x06, &body)
}

const DER_NULL: &[u8] = &[0x05, 0x00];

fn alg_id(dotted: &str, with_null: bool) -> Vec<u8> {
    let params: &[u8] = if with_null { DER_NULL } else { &[] };
    seq(&[&oid(dotted), params])
}

// ---------------------------------------------------------------------------
// Time
// ---------------------------------------------------------------------------

/// Moment written into the signature, with the signer's UTC offset for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningTime {
    pub unix_seconds: i64,
    pub utc_offset_minutes: i32,
}

impl SigningTime {
    pub fn now(utc_offset_minutes: i32) -> Self {
        let unix_seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Self {
            unix_seconds,
            utc_offset_minutes: utc_offset_minutes.clamp(-14 * 60, 14 * 60),
        }
    }

    /// Local calendar fields: year, month, day, hour, minute, second.
    fn local_fields(self) -> [i64; 6] {
        civil(self.unix_seconds + i64::from(self.utc_offset_minutes) * 60)
    }

    fn offset_parts(self) -> (char, i32, i32) {
        let sign = if self.utc_offset_minutes < 0 {
            '-'
        } else {
            '+'
        };
        let abs = self.utc_offset_minutes.abs();
        (sign, abs / 60, abs % 60)
    }

    fn pdf_date(self) -> String {
        let [y, mo, d, h, mi, s] = self.local_fields();
        let (sign, oh, om) = self.offset_parts();
        format!("D:{y:04}{mo:02}{d:02}{h:02}{mi:02}{s:02}{sign}{oh:02}'{om:02}'")
    }

    fn display(self) -> String {
        let [y, mo, d, h, mi, s] = self.local_fields();
        let (sign, oh, om) = self.offset_parts();
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} {sign}{oh:02}:{om:02}")
    }

    /// Same layout as `SignatureCertInfo::not_before` / `not_after`, so the two compare as text.
    fn utc_sortable(self) -> String {
        let [y, mo, d, h, mi, s] = civil(self.unix_seconds);
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
    }
}

/// Gregorian calendar fields of a Unix timestamp (days-from-civil algorithm inverted).
fn civil(unix: i64) -> [i64; 6] {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    [year, month, day, secs / 3600, secs / 60 % 60, secs % 60]
}

/// X.509 `Time`: UTCTime through 2049, GeneralizedTime afterwards (RFC 5280, 4.1.2.5).
fn asn1_time(unix: i64) -> Vec<u8> {
    let [y, mo, d, h, mi, s] = civil(unix);
    if (1950..2050).contains(&y) {
        let text = format!("{:02}{mo:02}{d:02}{h:02}{mi:02}{s:02}Z", y % 100);
        tlv(0x17, text.as_bytes())
    } else {
        tlv(
            0x18,
            format!("{y:04}{mo:02}{d:02}{h:02}{mi:02}{s:02}Z").as_bytes(),
        )
    }
}

// ---------------------------------------------------------------------------
// Digital identity (PKCS#12)
// ---------------------------------------------------------------------------

enum SigningKey {
    Rsa(Box<rsa::PrivateKey>),
    P256(Box<p256::ecdsa::SigningKey>),
    P384(Box<p384::ecdsa::SigningKey>),
}

impl SigningKey {
    fn from_pkcs8(der: &[u8]) -> Option<Self> {
        if let Ok(k) = rsa::PrivateKey::from_pkcs8_der(der) {
            return Some(Self::Rsa(Box::new(k)));
        }
        if let Ok(k) = p256::ecdsa::SigningKey::from_pkcs8_der(der) {
            return Some(Self::P256(Box::new(k)));
        }
        p384::ecdsa::SigningKey::from_pkcs8_der(der)
            .ok()
            .map(|k| Self::P384(Box::new(k)))
    }

    fn public_spki(&self) -> Result<Vec<u8>> {
        let doc = match self {
            Self::Rsa(k) => k.to_public_key().to_public_key_der(),
            Self::P256(k) => k.verifying_key().to_public_key_der(),
            Self::P384(k) => k.verifying_key().to_public_key_der(),
        }
        .map_err(|e| invalid(format!("Cannot encode public key: {e}")))?;
        Ok(doc.as_bytes().to_vec())
    }

    fn label(&self) -> String {
        use rsa::traits::PublicKeyParts;
        match self {
            Self::Rsa(k) => format!("RSA {}", k.n().bit_width()),
            Self::P256(_) => "ECDSA P-256".to_string(),
            Self::P384(_) => "ECDSA P-384".to_string(),
        }
    }

    fn digest_oid(&self) -> &'static str {
        match self {
            Self::P384(_) => OID_SHA384,
            _ => OID_SHA256,
        }
    }

    fn digest(&self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut h = D::new();
            for p in parts {
                h.update(p);
            }
            h.finalize().to_vec()
        }
        match self {
            Self::P384(_) => run::<Sha384>(parts),
            _ => run::<Sha256>(parts),
        }
    }

    /// `signatureAlgorithm` of a CMS `SignerInfo`.
    fn cms_alg(&self) -> Vec<u8> {
        match self {
            Self::Rsa(_) => alg_id(OID_RSA, true),
            Self::P256(_) => alg_id(OID_ECDSA_SHA256, false),
            Self::P384(_) => alg_id(OID_ECDSA_SHA384, false),
        }
    }

    /// `signatureAlgorithm` of an X.509 certificate.
    fn cert_alg(&self) -> Vec<u8> {
        match self {
            Self::Rsa(_) => alg_id(OID_SHA256_RSA, true),
            other => other.cms_alg(),
        }
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        let fail = |e: rsa::signature::Error| invalid(format!("Signing failed: {e}"));
        Ok(match self {
            Self::Rsa(k) => rsa::pkcs1v15::SigningKey::<Sha256>::new((**k).clone())
                .try_sign_with_rng(&mut getrandom::SysRng, message)
                .map_err(fail)?
                .to_vec(),
            Self::P256(k) => {
                let sig: p256::ecdsa::Signature = k.try_sign(message).map_err(fail)?;
                sig.to_der().as_bytes().to_vec()
            }
            Self::P384(k) => {
                let sig: p384::ecdsa::Signature = k.try_sign(message).map_err(fail)?;
                sig.to_der().as_bytes().to_vec()
            }
        })
    }
}

/// Private key and certificate chain loaded from a `.p12` / `.pfx` file.
pub struct SigningIdentity {
    key: SigningKey,
    /// Leaf first.
    chain: Vec<Vec<u8>>,
}

/// What a user needs to see to recognise a digital ID before signing with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningIdentityInfo {
    pub common_name: String,
    pub key_type: String,
    pub chain_length: usize,
    /// "valid" | "expired" | "not_yet_valid"
    pub validity: String,
    pub certificate: SignatureCertInfo,
}

impl SigningIdentity {
    pub fn from_pkcs12(data: &[u8], password: &str) -> Result<Self> {
        let archive = Pkcs12Archive::from_pkcs12(data, password).map_err(|e| match e {
            p12_keystore::error::Error::MacError(_)
            | p12_keystore::error::Error::UnpadError
            | p12_keystore::error::Error::Pkcs5Error(_) => PdfError::WrongIdPassword,
            other => invalid(format!("Cannot read this digital ID file: {other}")),
        })?;
        let certs: Vec<Vec<u8>> = archive
            .certs
            .iter()
            .map(|c| c.cert.as_der().to_vec())
            .collect();

        // Pair the key with its certificate by public key: `localKeyId` is optional in the wild.
        for bag in &archive.keys {
            let Some(key) = SigningKey::from_pkcs8(bag.key.as_der()) else {
                continue;
            };
            let spki = key.public_spki()?;
            let leaf = certs.iter().find(|der| {
                certificate_public_key(der).is_some_and(|theirs| same_public_key(&theirs, &spki))
            });
            if let Some(leaf) = leaf {
                return Ok(Self {
                    chain: build_chain(leaf, &certs),
                    key,
                });
            }
        }
        Err(invalid(if archive.keys.is_empty() {
            "This file has no private key, so it cannot be used to sign."
        } else {
            "No supported key and certificate pair in this file (RSA, ECDSA P-256 or P-384 required)."
        }))
    }

    pub fn from_pkcs12_file(path: &Path, password: &str) -> Result<Self> {
        const MAX_PKCS12_BYTES: u64 = 16 * 1024 * 1024;
        Self::from_pkcs12(
            &crate::load::read_bounded(path, MAX_PKCS12_BYTES)?,
            password,
        )
    }

    pub fn info(&self) -> Result<SigningIdentityInfo> {
        let certificate = certificate_info(&self.chain[0])
            .ok_or_else(|| invalid("The certificate in this digital ID is malformed."))?;
        let now = SigningTime::now(0).utc_sortable();
        let validity = if now > certificate.not_after {
            "expired"
        } else if now < certificate.not_before {
            "not_yet_valid"
        } else {
            "valid"
        };
        Ok(SigningIdentityInfo {
            common_name: common_name(&certificate.subject),
            key_type: self.key.label(),
            chain_length: self.chain.len(),
            validity: validity.to_string(),
            certificate,
        })
    }

    /// Detached CMS `SignedData` over the concatenation of `parts`.
    fn sign_cms(&self, parts: &[&[u8]], time: SigningTime) -> Result<Vec<u8>> {
        let leaf = &self.chain[0];
        let (issuer, serial) = issuer_and_serial(leaf)
            .ok_or_else(|| invalid("The certificate in this digital ID is malformed."))?;

        let attr = |id: &str, value: Vec<u8>| seq(&[&oid(id), &tlv(0x31, &value)]);
        // ESSCertIDv2 with its default hash algorithm (SHA-256) binds the certificate itself.
        let ess_cert = seq(&[&tlv(0x04, &Sha256::digest(leaf))]);
        let attrs = set_of(vec![
            attr(OID_CONTENT_TYPE, oid(OID_DATA)),
            attr(OID_SIGNING_TIME, asn1_time(time.unix_seconds)),
            attr(OID_MESSAGE_DIGEST, tlv(0x04, &self.key.digest(parts))),
            attr(OID_SIGNING_CERT_V2, seq(&[&seq(&[&ess_cert])])),
        ]);
        let signature = self.key.sign(&attrs)?;
        // The attributes are signed as a SET but stored under an implicit [0] tag.
        let mut stored_attrs = attrs;
        stored_attrs[0] = 0xA0;

        let digest_alg = alg_id(self.key.digest_oid(), true);
        let version = tlv(0x02, &[1]);
        let signer_info = seq(&[
            &version,
            &seq(&[&issuer, &serial]),
            &digest_alg,
            &stored_attrs,
            &self.key.cms_alg(),
            &tlv(0x04, &signature),
        ]);
        let signed_data = seq(&[
            &version,
            &tlv(0x31, &digest_alg),
            &seq(&[&oid(OID_DATA)]),
            &tlv(0xA0, &self.chain.concat()),
            &tlv(0x31, &signer_info),
        ]);
        Ok(seq(&[&oid(OID_SIGNED_DATA), &tlv(0xA0, &signed_data)]))
    }
}

fn common_name(subject: &str) -> String {
    subject
        .split(", ")
        .find_map(|p| p.strip_prefix("CN="))
        .unwrap_or(subject)
        .to_string()
}

/// Compare two `SubjectPublicKeyInfo` values by key bits; algorithm parameters may be encoded
/// differently (absent vs NULL).
fn same_public_key(a: &[u8], b: &[u8]) -> bool {
    let bits = |spki: &[u8]| {
        let (node, _) = parse_der_one(spki, 0)?;
        der_children(node).get(1).map(|n| n.content.to_vec())
    };
    matches!((bits(a), bits(b)), (Some(x), Some(y)) if x == y)
}

fn issuer_and_serial(cert: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (root, _) = parse_der_one(cert, 0)?;
    let tbs = der_children(*der_children(root).first()?);
    let off = usize::from(tbs.first()?.tag == 0xA0);
    Some((tbs.get(off + 2)?.raw.to_vec(), tbs.get(off)?.raw.to_vec()))
}

fn subject_and_issuer(cert: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (root, _) = parse_der_one(cert, 0)?;
    let tbs = der_children(*der_children(root).first()?);
    let off = usize::from(tbs.first()?.tag == 0xA0);
    Some((
        tbs.get(off + 4)?.raw.to_vec(),
        tbs.get(off + 2)?.raw.to_vec(),
    ))
}

/// Leaf certificate followed by every issuer available in the same file.
fn build_chain(leaf: &[u8], pool: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut chain = vec![leaf.to_vec()];
    while let Some((subject, issuer)) = chain.last().and_then(|c| subject_and_issuer(c)) {
        if subject == issuer {
            break;
        }
        let next = pool.iter().find(|c| {
            !chain.contains(c) && subject_and_issuer(c).is_some_and(|(s, _)| s == issuer)
        });
        match next {
            Some(cert) => chain.push(cert.clone()),
            None => break,
        }
    }
    chain
}

/// Details of a new self-signed digital ID.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewIdentity {
    pub common_name: String,
    pub organization: Option<String>,
    pub email: Option<String>,
    /// Two-letter ISO 3166 country code.
    pub country: Option<String>,
    /// Validity in years, 1 to 10.
    pub years: u32,
    /// "rsa2048" (default) | "rsa3072" | "p256"
    pub key_type: Option<String>,
}

/// Save a digital ID so that only the current user can read it (on Unix; elsewhere the folder's
/// own permissions apply).
pub fn write_identity_file(path: &Path, pkcs12: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        open.mode(0o600);
        if path.exists() {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    let mut file = open.open(path)?;
    file.write_all(pkcs12)?;
    file.sync_all()?;
    Ok(())
}

/// Create a self-signed digital ID and return it as a password-protected PKCS#12 file.
pub fn create_identity_pkcs12(details: &NewIdentity, password: &str) -> Result<Vec<u8>> {
    let clean = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    };
    let cn = details.common_name.trim();
    if cn.is_empty() || cn.chars().count() > 64 {
        return Err(invalid("Enter a name of 1 to 64 characters."));
    }
    if password.chars().count() < MIN_ID_PASSWORD_CHARS {
        return Err(invalid(format!(
            "Use a password of at least {MIN_ID_PASSWORD_CHARS} characters."
        )));
    }
    let country = clean(&details.country).map(|c| c.to_ascii_uppercase());
    if let Some(c) = &country
        && (c.len() != 2 || !c.bytes().all(|b| b.is_ascii_uppercase()))
    {
        return Err(invalid(
            "Country must be a two-letter code, for example VN.",
        ));
    }
    let email = clean(&details.email);
    if let Some(e) = &email
        && (!e.is_ascii() || !e.contains('@'))
    {
        return Err(invalid("Enter a valid e-mail address."));
    }

    let mut rng = getrandom::SysRng;
    let rsa_key = |rng: &mut getrandom::SysRng, bits| {
        rsa::PrivateKey::new(rng, bits)
            .map(|k| SigningKey::Rsa(Box::new(k)))
            .map_err(|e| invalid(format!("Key generation failed: {e}")))
    };
    let key = match details.key_type.as_deref().unwrap_or("rsa2048") {
        "rsa2048" => rsa_key(&mut rng, 2048)?,
        "rsa3072" => rsa_key(&mut rng, 3072)?,
        "p256" => {
            use p256::elliptic_curve::Generate;
            let k = p256::ecdsa::SigningKey::try_generate_from_rng(&mut rng)
                .map_err(|e| invalid(format!("Key generation failed: {e}")))?;
            SigningKey::P256(Box::new(k))
        }
        other => return Err(invalid(format!("Unknown key type '{other}'."))),
    };

    let mut rdns = Vec::new();
    let mut push = |id: &str, tag: u8, value: &str| {
        rdns.push(tlv(0x31, &seq(&[&oid(id), &tlv(tag, value.as_bytes())])));
    };
    if let Some(c) = &country {
        push("2.5.4.6", 0x13, c);
    }
    if let Some(o) = clean(&details.organization) {
        push("2.5.4.10", 0x0C, &o);
    }
    push("2.5.4.3", 0x0C, cn);
    if let Some(e) = &email {
        push("1.2.840.113549.1.9.1", 0x16, e);
    }
    let name = tlv(0x30, &rdns.concat());

    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).map_err(|e| invalid(format!("Random generator failed: {e}")))?;
    // Positive and without a redundant leading zero octet.
    serial[0] = (serial[0] & 0x7F) | 0x40;

    let now = SigningTime::now(0).unix_seconds;
    let years = i64::from(details.years.clamp(1, 10));
    let spki = key.public_spki()?;
    let ext = |id: &str, critical: bool, value: Vec<u8>| {
        let crit: &[u8] = if critical { &[0x01, 0x01, 0xFF] } else { &[] };
        seq(&[&oid(id), crit, &tlv(0x04, &value)])
    };
    let extensions = tlv(
        0x30,
        &[
            ext("2.5.29.19", true, seq(&[])),
            // keyUsage: digitalSignature + nonRepudiation
            ext("2.5.29.15", true, vec![0x03, 0x02, 0x06, 0xC0]),
            // extKeyUsage: e-mail protection + authentic documents
            ext(
                "2.5.29.37",
                false,
                seq(&[&oid("1.3.6.1.5.5.7.3.4"), &oid("1.2.840.113583.1.1.5")]),
            ),
            ext("2.5.29.14", false, tlv(0x04, &Sha256::digest(&spki)[..20])),
        ]
        .concat(),
    );
    let sig_alg = key.cert_alg();
    let tbs = seq(&[
        &tlv(0xA0, &tlv(0x02, &[2])),
        &tlv(0x02, &serial),
        &sig_alg,
        &name,
        // Backdated a little so a slightly slow clock elsewhere does not reject it.
        &seq(&[&asn1_time(now - 3600), &asn1_time(now + years * 31_557_600)]),
        &name,
        &spki,
        &tlv(0xA3, &extensions),
    ]);
    let signature = key.sign(&tbs)?;
    let cert = seq(&[
        &tbs,
        &sig_alg,
        &tlv(0x03, &[&[0u8], &signature[..]].concat()),
    ]);

    let pkcs8 = match &key {
        SigningKey::Rsa(k) => k.to_pkcs8_der(),
        SigningKey::P256(k) => k.to_pkcs8_der(),
        SigningKey::P384(k) => k.to_pkcs8_der(),
    }
    .map_err(|e| invalid(format!("Cannot encode private key: {e}")))?;
    let p12_err = |e: p12_keystore::error::Error| invalid(format!("Cannot build digital ID: {e}"));
    let mut store = KeyStore::new();
    store.add_entry(
        cn,
        KeyStoreEntry::PrivateKeyChain(PrivateKeyChain::new(
            &serial[..],
            P12PrivateKey::from_der(pkcs8.as_bytes()).map_err(p12_err)?,
            [Certificate::from_der(&cert).map_err(p12_err)?],
        )),
    );
    store.writer(password).write().map_err(p12_err)
}

// ---------------------------------------------------------------------------
// PDF signing
// ---------------------------------------------------------------------------

/// Captions of the visible signature block.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppearanceLabels {
    pub signed_by: String,
    pub date: String,
    pub reason: String,
    pub location: String,
}

impl Default for AppearanceLabels {
    fn default() -> Self {
        Self {
            signed_by: "Digitally signed by".into(),
            date: "Date".into(),
            reason: "Reason".into(),
            location: "Location".into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CertSignOptions {
    /// Page that carries the signature widget (1-based).
    pub page: u32,
    /// Visible box on the page; `None` creates an invisible signature.
    pub rect: Option<NormalizedRect>,
    /// Sign this existing empty signature field instead of adding one; it defines page and box.
    pub field_name: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    pub contact: Option<String>,
    /// Handwritten signature (PNG with alpha) drawn next to the details.
    pub image_png: Option<Vec<u8>>,
    /// Draw name, date, reason and location.
    pub show_details: bool,
    pub labels: AppearanceLabels,
    /// Certify the document so that any later change invalidates it. First signature only.
    pub lock_document: bool,
    pub time: Option<SigningTime>,
}

fn text_string(text: &str) -> Object {
    if text.is_ascii() {
        return Object::String(text.as_bytes().to_vec(), StringFormat::Literal);
    }
    let mut bytes = vec![0xFE, 0xFF];
    bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
    Object::String(bytes, StringFormat::Hexadecimal)
}

/// One word of the visible block with its width in 1/1000 em.
struct Word {
    /// (operand, format, x offset in 1/1000 em)
    glyphs: Vec<(Vec<u8>, StringFormat, f32)>,
    width: f32,
}

const HELVETICA_SPACE: f32 = 278.0;

/// Prepare every word of `lines`, embedding an installed font only when Helvetica cannot show the
/// text (Vietnamese, CJK, Cyrillic...). Returns the `/Font` resource dictionary to use.
fn prepare_words(doc: &mut Document, lines: &[String]) -> Result<(Vec<Vec<Word>>, Dictionary)> {
    let words: Vec<Vec<&str>> = lines
        .iter()
        .map(|l| l.split_whitespace().collect())
        .collect();
    // `?` marks a character WinAnsi cannot encode, unless the text really contains one.
    let winansi_ok = words.iter().flatten().all(|w| {
        encode_winansi_bytes(w)
            .iter()
            .filter(|b| **b == b'?')
            .count()
            == w.matches('?').count()
    });
    if winansi_ok {
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1",
            "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
        });
        let prepared = words
            .iter()
            .map(|line| {
                line.iter()
                    .map(|w| Word {
                        glyphs: vec![(encode_winansi_bytes(w), StringFormat::Literal, 0.0)],
                        width: crate::edit_in_place::estimate_text_width(w, 1000.0, "sans", false),
                    })
                    .collect()
            })
            .collect();
        return Ok((prepared, dictionary! { "F0" => font }));
    }

    // The font embedder writes into a page's resources, so give it a throwaway page.
    let scratch =
        doc.add_object(dictionary! { "Type" => "Page", "Resources" => Dictionary::new() });
    let flat: Vec<&str> = words.iter().flatten().copied().collect();
    let embedded =
        crate::fonts::embed_unicode_fallback_text(doc, scratch, &flat, Some("Arial"), false, false);
    let fonts = crate::edit_in_place::page_resources(doc, scratch);
    doc.objects.remove(&scratch);
    let embedded = embedded?;
    let font = fonts
        .get(b"Font")
        .and_then(Object::as_dict)
        .and_then(|f| f.get(embedded.font_key.as_bytes()))
        .cloned()?;
    let mut shaped = embedded
        .lines
        .into_iter()
        .zip(embedded.line_widths_1000)
        .map(|(glyphs, width)| Word {
            glyphs: glyphs
                .into_iter()
                .map(|g| {
                    (
                        g.cid.to_be_bytes().to_vec(),
                        StringFormat::Hexadecimal,
                        g.x_offset_1000,
                    )
                })
                .collect(),
            width,
        });
    let prepared = words
        .iter()
        .map(|line| shaped.by_ref().take(line.len()).collect())
        .collect();
    Ok((prepared, dictionary! { "F0" => font }))
}

const LINE_HEIGHT: f32 = 1.22;

/// Wrap words into visual lines no wider than `width` at `size`.
fn wrap(lines: &[Vec<Word>], size: f32, width: f32) -> Vec<Vec<&Word>> {
    let em = size / 1000.0;
    let mut out = Vec::new();
    for line in lines {
        let mut current: Vec<&Word> = Vec::new();
        let mut used = 0.0;
        for word in line {
            let advance = word.width * em;
            let gap = if current.is_empty() {
                0.0
            } else {
                HELVETICA_SPACE * em
            };
            if !current.is_empty() && used + gap + advance > width {
                out.push(std::mem::take(&mut current));
                used = advance;
            } else {
                used += gap + advance;
            }
            current.push(word);
        }
        out.push(current);
    }
    out
}

/// Largest font size at which all lines fit the box, and the resulting layout.
fn fit(lines: &[Vec<Word>], w: f32, h: f32, max: f32) -> (f32, Vec<Vec<&Word>>) {
    let widest = lines
        .iter()
        .flatten()
        .map(|word| word.width)
        .fold(1.0_f32, f32::max);
    let mut size = max;
    loop {
        let layout = wrap(lines, size, w);
        let fits = widest * size / 1000.0 <= w && layout.len() as f32 * size * LINE_HEIGHT <= h;
        if fits || size <= 1.5 {
            return (size, layout);
        }
        size -= 0.25;
    }
}

/// Text vertically centered in a box, left aligned.
fn draw_text(ops: &mut Vec<Operation>, lines: &[Vec<Word>], bx: [f32; 4], max_size: f32) {
    let [x, y, w, h] = bx;
    if w < 2.0 || h < 2.0 || lines.is_empty() {
        return;
    }
    let (size, layout) = fit(lines, w, h, max_size);
    let em = size / 1000.0;
    let block = layout.len() as f32 * size * LINE_HEIGHT;
    let mut baseline = y + h - (h - block).max(0.0) / 2.0 - size * 0.95;
    ops.push(Operation::new("BT", vec![]));
    ops.push(Operation::new("Tf", vec!["F0".into(), size.into()]));
    ops.push(Operation::new(
        "rg",
        vec![0.07.into(), 0.09.into(), 0.15.into()],
    ));
    for line in layout {
        let mut cursor = x;
        for word in line {
            for (bytes, format, offset) in &word.glyphs {
                ops.push(Operation::new(
                    "Tm",
                    vec![
                        1.into(),
                        0.into(),
                        0.into(),
                        1.into(),
                        (cursor + offset * em).into(),
                        baseline.into(),
                    ],
                ));
                ops.push(Operation::new(
                    "Tj",
                    vec![Object::String(bytes.clone(), *format)],
                ));
            }
            cursor += (word.width + HELVETICA_SPACE) * em;
        }
        baseline -= size * LINE_HEIGHT;
    }
    ops.push(Operation::new("ET", vec![]));
}

/// Build the `/AP /N` form for a `w` x `h` point box.
fn build_appearance(
    doc: &mut Document,
    w: f32,
    h: f32,
    rotation_matrix: [f32; 4],
    signer: &str,
    options: &CertSignOptions,
    time: SigningTime,
) -> Result<ObjectId> {
    let pad = (w.min(h) * 0.06).clamp(1.0, 5.0);
    let (iw, ih) = ((w - 2.0 * pad).max(1.0), (h - 2.0 * pad).max(1.0));
    let mut ops = Vec::new();
    let mut resources = Dictionary::new();

    // Side by side for wide boxes, details only when there is nothing to put on the left.
    let left_w = if !options.show_details {
        iw
    } else if options.image_png.is_some() || w > h * 1.8 {
        iw * 0.42
    } else {
        0.0
    };
    let gap = if options.show_details && left_w > 0.0 {
        pad
    } else {
        0.0
    };

    let mut lines: Vec<String> = Vec::new();
    let name_left = options.image_png.is_none() && left_w > 0.0;
    if name_left {
        lines.push(signer.to_string());
    }
    let labels = &options.labels;
    if options.show_details {
        let field = |label: &str, value: &str| {
            let label = label.trim().trim_end_matches(':');
            format!("{label}: {value}")
        };
        lines.push(field(&labels.signed_by, signer));
        lines.push(field(&labels.date, &time.display()));
        for (label, value) in [
            (&labels.reason, &options.reason),
            (&labels.location, &options.location),
        ] {
            if let Some(v) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                lines.push(field(label, v));
            }
        }
    }
    if !lines.is_empty() {
        let (words, fonts) = prepare_words(doc, &lines)?;
        resources.set("Font", fonts);
        let (left, details) = words.split_at(usize::from(name_left));
        draw_text(&mut ops, left, [pad, pad, left_w, ih], 28.0);
        let x = pad + left_w + gap;
        draw_text(&mut ops, details, [x, pad, w - pad - x, ih], 10.0);
    }

    if let Some(png) = &options.image_png {
        let (image_id, px_w, px_h) = embed_rgba_image(doc, png)?;
        resources.set("XObject", dictionary! { "Im0" => image_id });
        let scale = (left_w / px_w as f32).min(ih / px_h as f32);
        let (dw, dh) = (px_w as f32 * scale, px_h as f32 * scale);
        ops.push(Operation::new("q", vec![]));
        ops.push(Operation::new(
            "cm",
            vec![
                dw.into(),
                0.into(),
                0.into(),
                dh.into(),
                (pad + (left_w - dw) / 2.0).into(),
                (pad + (ih - dh) / 2.0).into(),
            ],
        ));
        ops.push(Operation::new("Do", vec!["Im0".into()]));
        ops.push(Operation::new("Q", vec![]));
    }

    let [a, b, c, d] = rotation_matrix;
    let form = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), w.into(), h.into()],
            "Matrix" => vec![a.into(), b.into(), c.into(), d.into(), 0.into(), 0.into()],
            "Resources" => resources,
        },
        Content { operations: ops }.encode()?,
    );
    Ok(doc.add_object(form))
}

/// An empty signature field already present in the document.
struct EmptyField {
    field_id: ObjectId,
    widget_id: ObjectId,
}

/// Signature fields with their full names; `None` marks one that is already signed.
fn signature_fields(doc: &Document) -> Vec<(String, Option<EmptyField>)> {
    fn walk(
        doc: &Document,
        id: ObjectId,
        prefix: &str,
        seen: &mut HashSet<ObjectId>,
        out: &mut Vec<(String, Option<EmptyField>)>,
    ) {
        if !seen.insert(id) {
            return;
        }
        let Ok(dict) = doc.get_dictionary(id) else {
            return;
        };
        let own = dict
            .get(b"T")
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .and_then(crate::sign::decode_pdf_text_string)
            .unwrap_or_default();
        let name = match (prefix.is_empty(), own.is_empty()) {
            (true, _) => own,
            (false, true) => prefix.to_string(),
            (false, false) => format!("{prefix}.{own}"),
        };
        let kids: Vec<ObjectId> = dict
            .get(b"Kids")
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .and_then(|o| o.as_array().ok())
            .map(|a| a.iter().filter_map(|k| k.as_reference().ok()).collect())
            .unwrap_or_default();
        let is_sig = dict
            .get(b"FT")
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .and_then(|o| o.as_name().ok())
            == Some(b"Sig");
        if is_sig {
            let widget_id = if dict.has(b"Rect") {
                Some(id)
            } else {
                kids.first().copied()
            };
            let empty = widget_id
                .filter(|_| !dict.has(b"V"))
                .map(|widget_id| EmptyField {
                    field_id: id,
                    widget_id,
                });
            out.push((name, empty));
            return;
        }
        if kids.is_empty() {
            out.push((name, None));
            return;
        }
        for kid in kids {
            walk(doc, kid, &name, seen, out);
        }
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let fields = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"AcroForm").ok())
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| o.as_dict().ok())
        .and_then(|a| a.get(b"Fields").ok())
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| o.as_array().ok());
    for id in fields
        .into_iter()
        .flatten()
        .filter_map(|o| o.as_reference().ok())
    {
        walk(doc, id, "", &mut seen, &mut out);
    }
    out
}

/// Permission level of an existing certification signature (`/Perms /DocMDP`).
fn certification_level(doc: &Document) -> Option<i64> {
    let get = |d: &Dictionary, key: &[u8]| {
        d.get(key)
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .and_then(|o| o.as_dict().ok())
            .cloned()
    };
    let sig = get(&get(doc.catalog().ok()?, b"Perms")?, b"DocMDP")?;
    let reference = resolve_obj(doc, sig.get(b"Reference").ok()?)?
        .as_array()
        .ok()?
        .first()?;
    let params = get(
        resolve_obj(doc, reference)?.as_dict().ok()?,
        b"TransformParams",
    )?;
    Some(params.get(b"P").and_then(Object::as_i64).unwrap_or(2))
}

/// Append `item` to the array stored under `key` of dictionary `owner`, which must already have
/// been copied into the new revision. The array may be direct, indirect or missing.
fn append_to_array(
    inc: &mut IncrementalDocument,
    owner: ObjectId,
    key: &str,
    item: Object,
) -> Result<()> {
    let existing = inc
        .new_document
        .get_dictionary(owner)?
        .get(key.as_bytes())
        .ok()
        .cloned();
    match existing {
        Some(Object::Reference(id)) => {
            inc.opt_clone_object_to_new_document(id)?;
            inc.new_document
                .get_object_mut(id)?
                .as_array_mut()?
                .push(item);
        }
        Some(Object::Array(mut list)) => {
            list.push(item);
            inc.new_document
                .get_object_mut(owner)?
                .as_dict_mut()?
                .set(key, list);
        }
        _ => inc
            .new_document
            .get_object_mut(owner)?
            .as_dict_mut()?
            .set(key, vec![item]),
    }
    Ok(())
}

/// Copy the AcroForm into the new revision as an indirect object and return its id.
fn acroform_for_update(inc: &mut IncrementalDocument, catalog_id: ObjectId) -> Result<ObjectId> {
    let existing = inc
        .get_prev_documents()
        .get_dictionary(catalog_id)?
        .get(b"AcroForm")
        .ok()
        .cloned();
    if let Some(Object::Reference(id)) = existing
        && inc.get_prev_documents().get_dictionary(id).is_ok()
    {
        inc.opt_clone_object_to_new_document(id)?;
        return Ok(id);
    }
    let form = match existing {
        Some(Object::Dictionary(d)) => d,
        _ => Dictionary::new(),
    };
    let id = inc.new_document.add_object(form);
    inc.new_document
        .get_object_mut(catalog_id)?
        .as_dict_mut()?
        .set("AcroForm", id);
    Ok(id)
}

const RANGE_SENTINEL: i64 = 9_999_999_999;

fn find_once(haystack: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    let mut hits = haystack[from..]
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| *w == needle)
        .map(|(i, _)| from + i);
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}

/// Sign a PDF with a certificate and write the signed revision to `output`.
///
/// Returns the name of the signature field.
pub fn sign_pdf_with_certificate(
    input: &Path,
    identity: &SigningIdentity,
    options: &CertSignOptions,
    output: &Path,
) -> Result<String> {
    let info = identity.info()?;
    match info.validity.as_str() {
        "expired" => {
            return Err(invalid(format!(
                "This certificate expired on {}.",
                info.certificate.not_after
            )));
        }
        "not_yet_valid" => {
            return Err(invalid(format!(
                "This certificate is not valid before {}.",
                info.certificate.not_before
            )));
        }
        _ => {}
    }

    let mut original = crate::load::read_bounded(input, crate::load::MAX_PDF_FILE_BYTES)?;
    let mut prev = crate::load::parse_original(&original)?;
    if prev.is_encrypted() || prev.encryption_state.is_some() {
        return Err(invalid(
            "Remove the password protection before signing this PDF.",
        ));
    }
    let already_signed = inspect_signatures_bytes(&original)?
        .iter()
        .any(|s| s.signed);
    if prev.xref_start == 0 {
        // The cross-reference table was damaged and rebuilt by scanning, so there is nothing to
        // link an update to: write a clean copy first.
        if already_signed {
            return Err(invalid(
                "This PDF is damaged and already signed; repairing it would invalidate the existing signature.",
            ));
        }
        original = Vec::new();
        prev.save_to(&mut original)?;
        prev = Document::load_mem(&original)?;
    }
    if certification_level(&prev) == Some(1) {
        return Err(invalid(
            "This PDF is certified and locked: its author does not allow further signatures.",
        ));
    }
    if options.lock_document && already_signed {
        return Err(invalid(
            "Only the first signature can lock a document; this one is already signed.",
        ));
    }

    let pages = prev.get_pages();
    let total = pages.len() as u32;
    let fields = signature_fields(&prev);

    // Resolve the target: an existing empty field, or a new widget on the requested page.
    let existing = match options.field_name.as_deref() {
        None => None,
        Some(wanted) => match fields.iter().find(|(n, _)| n == wanted) {
            Some((_, Some(empty))) => Some((wanted.to_string(), empty)),
            Some((_, None)) => {
                return Err(invalid(format!("Field '{wanted}' is already signed.")));
            }
            None => return Err(invalid(format!("No signature field named '{wanted}'."))),
        },
    };
    let page_id = match &existing {
        None => *pages.get(&options.page).ok_or(PdfError::PageOutOfRange {
            page: options.page,
            total,
        })?,
        Some((_, field)) => pages
            .values()
            .copied()
            .find(|pid| {
                prev.get_dictionary(*pid)
                    .ok()
                    .and_then(|p| p.get(b"Annots").ok())
                    .and_then(|o| resolve_obj(&prev, o))
                    .and_then(|o| o.as_array().ok())
                    .is_some_and(|a| {
                        a.iter()
                            .any(|o| o.as_reference().ok() == Some(field.widget_id))
                    })
            })
            .or_else(|| pages.values().next().copied())
            .ok_or(PdfError::PageOutOfRange { page: 1, total })?,
    };

    // Box in PDF user space plus its size as displayed (after page rotation).
    let matrix = displayed_to_user(&prev, page_id);
    let user_rect = match &existing {
        Some((_, field)) => {
            let nums: Vec<f32> = prev
                .get_dictionary(field.widget_id)?
                .get(b"Rect")
                .ok()
                .and_then(|o| resolve_obj(&prev, o))
                .and_then(|o| o.as_array().ok())
                .map(|a| a.iter().filter_map(|v| v.as_float().ok()).collect())
                .unwrap_or_default();
            match nums[..] {
                [x0, y0, x1, y1] => [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)],
                _ => [0.0; 4],
            }
        }
        None => match options.rect {
            Some(r) => {
                let (pw, ph) = displayed_size(&prev, page_id);
                let w = r.width.clamp(0.005, 1.0) * pw;
                let h = r.height.clamp(0.005, 1.0) * ph;
                let x = (r.x.clamp(0.0, 1.0) * pw).min(pw - w);
                let y = (ph - r.y.clamp(0.0, 1.0) * ph - h).max(0.0);
                let map = |px: f32, py: f32| {
                    (
                        matrix[0] * px + matrix[2] * py + matrix[4],
                        matrix[1] * px + matrix[3] * py + matrix[5],
                    )
                };
                let (ax, ay) = map(x, y);
                let (bx, by) = map(x + w, y + h);
                [ax.min(bx), ay.min(by), ax.max(bx), ay.max(by)]
            }
            None => [0.0; 4],
        },
    };
    let (uw, uh) = (user_rect[2] - user_rect[0], user_rect[3] - user_rect[1]);
    let (box_w, box_h) = match page_rotation(&prev, page_id) {
        90 | 270 => (uh, uw),
        _ => (uw, uh),
    };
    let visible = box_w > 1.0 && box_h > 1.0;

    let catalog_id = prev.trailer.get(b"Root")?.as_reference()?;
    let prev_len = original.len();
    let mut inc = IncrementalDocument::create_from(original, prev);
    // Entries describing the previous cross-reference section must not leak into the new trailer.
    for key in [
        &b"XRefStm"[..],
        b"Type",
        b"W",
        b"Index",
        b"Filter",
        b"DecodeParms",
        b"Length",
    ] {
        inc.new_document.trailer.remove(key);
    }
    inc.opt_clone_object_to_new_document(catalog_id)?;

    let time = options.time.unwrap_or_else(|| SigningTime::now(0));
    let appearance = visible
        .then(|| {
            build_appearance(
                &mut inc.new_document,
                box_w,
                box_h,
                [matrix[0], matrix[1], matrix[2], matrix[3]],
                &info.common_name,
                options,
                time,
            )
        })
        .transpose()?;

    // Room for the CMS blob: certificates, attributes, signature and some slack.
    let cms_capacity = identity.chain.iter().map(Vec::len).sum::<usize>() + 2048;
    let mut marker = vec![0u8; cms_capacity];
    getrandom::fill(&mut marker[..16])
        .map_err(|e| invalid(format!("Random generator failed: {e}")))?;

    let mut sig = dictionary! {
        "Type" => "Sig",
        "Filter" => "Adobe.PPKLite",
        "SubFilter" => "adbe.pkcs7.detached",
        "ByteRange" => vec![
            0.into(),
            RANGE_SENTINEL.into(),
            RANGE_SENTINEL.into(),
            RANGE_SENTINEL.into(),
        ],
        "Contents" => Object::String(marker.clone(), StringFormat::Hexadecimal),
        "Name" => text_string(&info.common_name),
        "M" => text_string(&time.pdf_date()),
    };
    for (key, value) in [
        ("Reason", &options.reason),
        ("Location", &options.location),
        ("ContactInfo", &options.contact),
    ] {
        if let Some(v) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            sig.set(key, text_string(v));
        }
    }
    if options.lock_document {
        sig.set(
            "Reference",
            vec![Object::Dictionary(dictionary! {
                "Type" => "SigRef",
                "TransformMethod" => "DocMDP",
                "TransformParams" => dictionary! {
                    "Type" => "TransformParams", "P" => 1, "V" => Object::Name(b"1.2".to_vec()),
                },
            })],
        );
    }
    let sig_id = inc.new_document.add_object(sig);
    if options.lock_document {
        inc.new_document
            .get_object_mut(catalog_id)?
            .as_dict_mut()?
            .set("Perms", dictionary! { "DocMDP" => sig_id });
    }

    let form_id = acroform_for_update(&mut inc, catalog_id)?;
    let field_name = match existing {
        Some((name, field)) => {
            inc.opt_clone_object_to_new_document(field.field_id)?;
            inc.opt_clone_object_to_new_document(field.widget_id)?;
            inc.new_document
                .get_object_mut(field.field_id)?
                .as_dict_mut()?
                .set("V", sig_id);
            let widget = inc
                .new_document
                .get_object_mut(field.widget_id)?
                .as_dict_mut()?;
            widget.set("F", 132);
            if let Some(ap) = appearance {
                widget.set("AP", dictionary! { "N" => ap });
            }
            name
        }
        None => {
            let taken: HashSet<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
            let name = (1u32..)
                .map(|i| format!("Signature{i}"))
                .find(|n| !taken.contains(n.as_str()))
                .unwrap_or_else(|| "Signature".to_string());
            let mut widget = dictionary! {
                "Type" => "Annot",
                "Subtype" => "Widget",
                "FT" => "Sig",
                "T" => text_string(&name),
                "V" => sig_id,
                // Print + Locked
                "F" => 132,
                "P" => page_id,
                "Rect" => user_rect.iter().map(|v| (*v).into()).collect::<Vec<Object>>(),
            };
            if let Some(ap) = appearance {
                widget.set("AP", dictionary! { "N" => ap });
            }
            let widget_id = inc.new_document.add_object(widget);
            inc.opt_clone_object_to_new_document(page_id)?;
            append_to_array(&mut inc, page_id, "Annots", widget_id.into())?;
            append_to_array(&mut inc, form_id, "Fields", widget_id.into())?;
            name
        }
    };
    // SignaturesExist + AppendOnly
    inc.new_document
        .get_object_mut(form_id)?
        .as_dict_mut()?
        .set("SigFlags", 3);

    let mut bytes = Vec::with_capacity(prev_len + 65_536);
    inc.save_to(&mut bytes)?;

    // Patch /ByteRange, then sign everything except the /Contents value.
    let internal = || invalid("Internal error while preparing the signature.");
    let hex_marker: Vec<u8> = marker[..16]
        .iter()
        .flat_map(|b| format!("{b:02X}").into_bytes())
        .collect();
    let gap_start = find_once(&bytes, prev_len, &hex_marker).ok_or_else(internal)? - 1;
    let gap_end = gap_start + 2 + cms_capacity * 2;
    if bytes.get(gap_start) != Some(&b'<') || bytes.get(gap_end - 1) != Some(&b'>') {
        return Err(internal());
    }
    let placeholder = format!("[0 {RANGE_SENTINEL} {RANGE_SENTINEL} {RANGE_SENTINEL}]");
    let range_at = find_once(&bytes, prev_len, placeholder.as_bytes()).ok_or_else(internal)?;
    let mut range = format!("[0 {gap_start} {gap_end} {}", bytes.len() - gap_end);
    while range.len() < placeholder.len() - 1 {
        range.push(' ');
    }
    range.push(']');
    bytes[range_at..range_at + placeholder.len()].copy_from_slice(range.as_bytes());

    let cms = identity.sign_cms(&[&bytes[..gap_start], &bytes[gap_end..]], time)?;
    if cms.len() > cms_capacity {
        return Err(internal());
    }
    let mut hex: Vec<u8> = Vec::with_capacity(cms_capacity * 2);
    for b in &cms {
        hex.extend_from_slice(format!("{b:02X}").as_bytes());
    }
    hex.resize(cms_capacity * 2, b'0');
    bytes[gap_start + 1..gap_end - 1].copy_from_slice(&hex);

    // Never hand out a file whose own signature does not verify.
    let ok = inspect_signatures_bytes(&bytes)?.iter().any(|s| {
        s.field_name == field_name
            && s.integrity_status == "valid_digest"
            && s.signature_verified == Some(true)
    });
    if !ok {
        return Err(invalid(
            "The signature could not be verified after signing; no file was written.",
        ));
    }
    crate::write_atomic(output, |file| Ok(std::io::Write::write_all(file, &bytes)?))?;
    Ok(field_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), [1970, 1, 1, 0, 0, 0]);
        assert_eq!(civil(951_782_400), [2000, 2, 29, 0, 0, 0]);
        assert_eq!(civil(1_798_761_599), [2026, 12, 31, 23, 59, 59]);
        assert_eq!(civil(-1), [1969, 12, 31, 23, 59, 59]);
    }

    #[test]
    fn der_lengths_and_oids() {
        assert_eq!(tlv(0x04, &[0; 200])[..3], [0x04, 0x81, 200]);
        assert_eq!(tlv(0x04, &[0; 300])[..4], [0x04, 0x82, 1, 44]);
        assert_eq!(
            oid(OID_DATA),
            [0x06, 9, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 1, 7, 1]
        );
    }

    #[test]
    fn pdf_date_keeps_local_offset() {
        let t = SigningTime {
            unix_seconds: 0,
            utc_offset_minutes: 420,
        };
        assert_eq!(t.pdf_date(), "D:19700101070000+07'00'");
        let west = SigningTime {
            unix_seconds: 0,
            utc_offset_minutes: -210,
        };
        assert_eq!(west.pdf_date(), "D:19691231203000-03'30'");
    }
}
