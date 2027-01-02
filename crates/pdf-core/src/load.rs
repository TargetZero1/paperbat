//! Compatibility for classic PDF cross-reference tables with CR CR row endings.
use lopdf::Document;
use std::io::{Error, ErrorKind, Read};
use std::path::Path;

/// Maximum PDF input size accepted by the shared loader (512 MiB).
///
/// This is a conservative safety ceiling for desktop, CLI, and library entry points.
/// The MCP server may apply a smaller per-server limit before calling into this loader.
pub const MAX_PDF_FILE_BYTES: u64 = 512 * 1024 * 1024;

/// Maximum decompressed page content stream size (64 MiB) to guard against
/// decompression bombs during inspection, layout analysis, and preflight.
pub(crate) const MAX_DECOMPRESSED_STREAM_BYTES: usize = 64 * 1024 * 1024;

pub(crate) fn page_content(doc: &Document, page_id: lopdf::ObjectId) -> crate::Result<Vec<u8>> {
    doc.get_page_content_with_limit(page_id, MAX_DECOMPRESSED_STREAM_BYTES)
        .map_err(|e| {
            crate::PdfError::InvalidInput(format!("Page content stream could not be decoded: {e}"))
        })
}

pub(crate) fn document_raw(path: &Path) -> lopdf::Result<Document> {
    Document::load_mem(&read(path)?)
}

pub(crate) fn document(path: &Path) -> crate::Result<Document> {
    let mut doc = match document_raw(path) {
        Ok(d) => d,
        Err(lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_)) => {
            return Err(crate::PdfError::PasswordRequired);
        }
        Err(e) => return Err(crate::PdfError::Lopdf(e)),
    };
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        return Err(crate::PdfError::PasswordRequired);
    }
    Ok(doc)
}

pub(crate) fn read_bounded(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size > max_bytes {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "File is too large ({} bytes); maximum supported size is {} bytes",
                size, max_bytes
            ),
        ));
    }

    // Bound the read itself as well as checking metadata, so a file that grows
    // between the metadata check and the read cannot bypass the limit.
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Error::new(
            ErrorKind::InvalidData,
            format!(
                "File exceeds the maximum supported size of {} bytes",
                max_bytes
            ),
        ));
    }
    Ok(bytes)
}

pub(crate) fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = read_bounded(path, MAX_PDF_FILE_BYTES)?;
    normalize_xref(&mut bytes);
    Ok(bytes)
}

// Signature checks must still hash the exact original bytes, including the xref.
pub(crate) fn parse_original(bytes: &[u8]) -> lopdf::Result<Document> {
    let mut data = std::borrow::Cow::Borrowed(bytes);
    if let Some(range) = classic_xref(bytes)
        && bytes[range].windows(2).any(|pair| pair == b"\r\r")
    {
        normalize_xref(data.to_mut());
    }
    Document::load_mem(&data)
}

// Follow startxref instead of searching arbitrary binary streams for row-like data.
fn classic_xref(bytes: &[u8]) -> Option<std::ops::Range<usize>> {
    let tail = &bytes[bytes.len().saturating_sub(1024)..];
    let marker = b"startxref";
    let pos = tail.windows(marker.len()).rposition(|w| w == marker)?;
    let digits = tail[pos + marker.len()..].trim_ascii_start();
    let end = digits.iter().position(|b| !b.is_ascii_digit())?;
    let offset = std::str::from_utf8(&digits[..end])
        .ok()?
        .parse::<usize>()
        .ok()?;
    let table = bytes.get(offset..)?.strip_prefix(b"xref")?;
    if !table.first()?.is_ascii_whitespace() {
        return None;
    }
    let end = table.windows(7).position(|w| w == b"trailer")?;
    let start = offset + 4;
    Some(start..start + end)
}

/// Keep every byte offset intact. Only the second CR in a 20-byte xref record
/// changes, and only in the buffer used for parsing.
pub(crate) fn normalize_xref(bytes: &mut [u8]) {
    let Some(range) = classic_xref(bytes) else {
        return;
    };
    let mut rows = &mut bytes[range];
    while let Some(end) = rows.iter().position(|b| matches!(b, b'\r' | b'\n')) {
        if end == 18
            && rows.get(18..20) == Some(b"\r\r")
            && rows[..10].iter().all(u8::is_ascii_digit)
            && rows[10] == b' '
            && rows[11..16].iter().all(u8::is_ascii_digit)
            && rows[16] == b' '
            && matches!(rows[17], b'f' | b'n')
        {
            rows[19] = b'\n';
        }
        rows = &mut rows[end + 1..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_files_larger_than_shared_limit_before_reading() {
        let path = std::env::temp_dir().join(format!(
            "paperbat-oversized-{}-{}.pdf",
            std::process::id(),
            MAX_PDF_FILE_BYTES
        ));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_PDF_FILE_BYTES + 1).unwrap();
        drop(file);

        let err = read(&path).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("too large"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn changes_only_double_cr_records_in_the_active_table() {
        let prefix = "stream\r0000000000 65535 f\r\rendstream\r";
        let suffix = format!("trailer\r<< /Size 5 >>\rstartxref\r{}\r%%EOF", prefix.len());
        let table = "xref\r0 3\r0000000000 65535 f\r\r0000000001 00000 n \n0000000002 00000 n\r\n4 1\r0000000004 00000 n\r\r";
        let mut bytes = format!("{prefix}{table}{suffix}").into_bytes();
        let expected = format!("{prefix}{}{suffix}", table.replace("\r\r", "\r\n"));
        normalize_xref(&mut bytes);
        assert_eq!(bytes, expected.as_bytes());
        normalize_xref(&mut bytes);
        assert_eq!(bytes, expected.as_bytes());
    }

    #[test]
    fn ignores_streams_and_invalid_offsets() {
        for offset in ["0", "999999999999999999999999", "99", "bad"] {
            let data = format!(
                "1 0 obj\nstream\n0000000000 65535 f\r\rendstream\nendobj\ntrailer\nstartxref\n{offset}\n%%EOF"
            );
            let mut bytes = data.as_bytes().to_vec();
            normalize_xref(&mut bytes);
            assert_eq!(bytes, data.as_bytes());
        }
    }

    #[test]
    fn read_bounded_rejects_files_above_limit() {
        let path = std::env::temp_dir().join(format!(
            "paperbat_read_bounded_test_{}.bin",
            std::process::id()
        ));
        std::fs::write(&path, vec![0xABu8; 128]).unwrap();

        let ok = read_bounded(&path, 128).unwrap();
        assert_eq!(ok.len(), 128);

        let err = read_bounded(&path, 64).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("too large"));

        std::fs::remove_file(path).unwrap();
    }
}
