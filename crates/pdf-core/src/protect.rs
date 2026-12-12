use crate::{PdfError, Result};
use lopdf::{
    Document, EncryptionState, EncryptionVersion, Permissions,
    encryption::crypt_filters::{Aes256CryptFilter, CryptFilter},
};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// Encrypt a PDF with PDF 2.0 AES-256 password protection (100% pure Rust).
pub fn protect_pdf(
    input: &Path,
    user_password: &str,
    owner_password: Option<&str>,
    output: &Path,
) -> Result<()> {
    if user_password.is_empty() {
        return Err(PdfError::InvalidInput("Password cannot be empty".into()));
    }

    let mut doc = Document::load(input)?;
    if doc.is_encrypted() {
        return Err(PdfError::InvalidInput(
            "Document is already password-protected; unlock it first".into(),
        ));
    }

    let mut file_key = [0u8; 32];
    fill_random_bytes(&mut file_key)?;

    // PDF spec requires a /ID entry in the trailer for encrypted documents
    if !doc.trailer.has(b"ID") {
        let mut id_bytes = [0u8; 16];
        fill_random_bytes(&mut id_bytes)?;
        let id_obj = lopdf::Object::String(id_bytes.to_vec(), lopdf::StringFormat::Hexadecimal);
        doc.trailer
            .set("ID", lopdf::Object::Array(vec![id_obj.clone(), id_obj]));
    }

    let mut crypt_filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
    crypt_filters.insert(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter));

    let owner_pw = owner_password
        .filter(|s| !s.is_empty())
        .unwrap_or(user_password);

    let state = EncryptionState::try_from(EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters,
        file_encryption_key: &file_key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: owner_pw,
        user_password,
        permissions: Permissions::all(),
    })?;

    doc.version = "2.0".to_string();
    doc.encrypt(&state)?;

    // Scrub raw 256-bit key material from stack immediately after encryption
    file_key.fill(0);
    std::hint::black_box(&file_key);

    crate::save_doc_atomic(&mut doc, output)?;
    Ok(())
}

fn fill_random_bytes(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|e| PdfError::InvalidInput(format!("OS CSPRNG failed: {e}")))
}
