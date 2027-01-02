use crate::{PdfError, Result};
use lopdf::{
    EncryptionState, EncryptionVersion, Permissions,
    encryption::crypt_filters::{Aes256CryptFilter, CryptFilter},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// Permissions requested for a password-protected PDF.
///
/// PDF permission flags are advisory and depend on viewer enforcement; they are
/// not a substitute for encryption or a guarantee against determined extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProtectPermissions {
    pub allow_printing: bool,
    pub allow_high_quality_printing: bool,
    pub allow_copying: bool,
    pub allow_modifying: bool,
    pub allow_annotations: bool,
    pub allow_form_filling: bool,
    pub allow_document_assembly: bool,
}

impl Default for ProtectPermissions {
    fn default() -> Self {
        Self {
            allow_printing: true,
            allow_high_quality_printing: true,
            allow_copying: true,
            allow_modifying: true,
            allow_annotations: true,
            allow_form_filling: true,
            allow_document_assembly: true,
        }
    }
}

impl ProtectPermissions {
    fn to_lopdf(self) -> Permissions {
        // PDF 2.0 requires the accessibility extraction bit to remain enabled.
        let mut permissions = Permissions::COPYABLE_FOR_ACCESSIBILITY;
        if self.allow_printing {
            permissions.insert(Permissions::PRINTABLE);
            if self.allow_high_quality_printing {
                permissions.insert(Permissions::PRINTABLE_IN_HIGH_QUALITY);
            }
        }
        if self.allow_copying {
            permissions.insert(Permissions::COPYABLE);
        }
        if self.allow_modifying {
            permissions.insert(Permissions::MODIFIABLE);
        }
        if self.allow_annotations {
            permissions.insert(Permissions::ANNOTABLE);
        }
        if self.allow_form_filling {
            permissions.insert(Permissions::FILLABLE);
        }
        if self.allow_document_assembly {
            permissions.insert(Permissions::ASSEMBLABLE);
        }
        permissions
    }
}

/// Encrypt a PDF with PDF 2.0 AES-256 password protection (100% pure Rust).
/// Existing callers retain the permissive behavior through the default options.
pub fn protect_pdf(
    input: &Path,
    user_password: &str,
    owner_password: Option<&str>,
    output: &Path,
) -> Result<()> {
    protect_pdf_with_permissions(
        input,
        user_password,
        owner_password,
        output,
        ProtectPermissions::default(),
    )
}

/// Encrypt a PDF with explicit viewer permission flags.
pub fn protect_pdf_with_permissions(
    input: &Path,
    user_password: &str,
    owner_password: Option<&str>,
    output: &Path,
    permissions: ProtectPermissions,
) -> Result<()> {
    if user_password.is_empty() {
        return Err(PdfError::InvalidInput("Password cannot be empty".into()));
    }

    let mut doc = crate::load::document_raw(input)?;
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
        permissions: permissions.to_lopdf(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_permissions_preserve_existing_permissive_behavior() {
        assert_eq!(ProtectPermissions::default().to_lopdf(), Permissions::all());
    }

    #[test]
    fn disabled_permissions_are_not_set() {
        let flags = ProtectPermissions {
            allow_printing: false,
            allow_high_quality_printing: false,
            allow_copying: false,
            allow_modifying: false,
            allow_annotations: false,
            allow_form_filling: false,
            allow_document_assembly: false,
        }
        .to_lopdf();

        assert!(!flags.contains(Permissions::PRINTABLE));
        assert!(!flags.contains(Permissions::PRINTABLE_IN_HIGH_QUALITY));
        assert!(!flags.contains(Permissions::COPYABLE));
        assert!(!flags.contains(Permissions::MODIFIABLE));
        assert!(!flags.contains(Permissions::ANNOTABLE));
        assert!(!flags.contains(Permissions::FILLABLE));
        assert!(!flags.contains(Permissions::ASSEMBLABLE));
        assert!(flags.contains(Permissions::COPYABLE_FOR_ACCESSIBILITY));
    }

    #[test]
    fn high_quality_printing_requires_printing() {
        let flags = ProtectPermissions {
            allow_printing: false,
            allow_high_quality_printing: true,
            ..ProtectPermissions::default()
        }
        .to_lopdf();
        assert!(!flags.contains(Permissions::PRINTABLE));
        assert!(!flags.contains(Permissions::PRINTABLE_IN_HIGH_QUALITY));
    }
}
