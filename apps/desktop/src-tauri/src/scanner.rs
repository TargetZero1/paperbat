#![forbid(unsafe_code)]

use pdf_core::{images_to_pdf, insert_file_pages_after};
use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(target_os = "windows")]
const WINDOWS_SCAN_SCRIPT: &str = r#"param([string]$OutBase)
$ErrorActionPreference = 'Stop'
$dm = New-Object -ComObject WIA.DeviceManager
$hasScanner = $false
foreach ($info in $dm.DeviceInfos) {
    if ([int]$info.Type -eq 1) {
        $hasScanner = $true
        break
    }
}
if (-not $hasScanner) {
    [Console]::Error.WriteLine('NO_SCANNER')
    exit 2
}
$dlg = New-Object -ComObject WIA.CommonDialog
try {
    $img = $dlg.ShowAcquireImage(1, 0, 131072, '{B96B3CAF-0728-11D3-9D7B-0000F81EF32E}', $false, $true, $false)
} catch [System.Runtime.InteropServices.COMException] {
    if ($_.Exception.ErrorCode -eq -2145320939) {
        [Console]::Error.WriteLine('NO_SCANNER')
        exit 2
    }
    throw
}
if ($null -eq $img) {
    [Console]::Error.WriteLine('SCAN_CANCELED')
    exit 3
}
$ext = [string]$img.FileExtension
if ([string]::IsNullOrWhiteSpace($ext)) {
    $ext = 'png'
}
$ext = ($ext.Trim().TrimStart('.').ToLowerInvariant()) -replace '[^a-z0-9]', ''
if ([string]::IsNullOrWhiteSpace($ext)) {
    $ext = 'png'
}
$outPath = "$OutBase.$ext"
if (Test-Path -LiteralPath $outPath) {
    Remove-Item -LiteralPath $outPath -Force
}
$img.SaveFile($outPath)
if (-not (Test-Path -LiteralPath $outPath)) {
    throw 'Scanner returned an image but did not write the output file.'
}
[Console]::Out.WriteLine($outPath)
"#;

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const PNG_IEND_CHUNK: &[u8] = b"IEND\xae\x42\x60\x82";

/// Validate magic bytes of scanned image data, recover an embedded complete PNG
/// if a noisy backend wrote text/HTML before it, and return clear actionable errors.
fn extract_valid_image_bytes(bytes: &[u8]) -> Result<(&[u8], &'static str), String> {
    if bytes.is_empty() {
        return Err("Scanner returned an empty image.".to_string());
    }
    if bytes.starts_with(PNG_MAGIC) {
        return Ok((bytes, "png"));
    }
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        return Ok((bytes, "jpg"));
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Ok((bytes, "tif"));
    }
    if bytes.starts_with(b"BM") {
        return Ok((bytes, "bmp"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Ok((bytes, "webp"));
    }
    if bytes.len() >= 3
        && bytes[0] == b'P'
        && matches!(bytes[1], b'4' | b'5' | b'6')
        && bytes[2].is_ascii_whitespace()
    {
        return Ok((bytes, "pnm"));
    }

    // Recover a complete PNG if a backend polluted stdout before emitting the image.
    if let Some(pos) = bytes.windows(PNG_MAGIC.len()).position(|w| w == PNG_MAGIC) {
        let tail = &bytes[pos..];
        if tail
            .windows(PNG_IEND_CHUNK.len())
            .any(|w| w == PNG_IEND_CHUNK)
        {
            return Ok((tail, "png"));
        }
    }

    let probe_len = bytes.len().min(512);
    let head_lower = String::from_utf8_lossy(&bytes[..probe_len]).to_ascii_lowercase();
    if head_lower.contains("<html") || head_lower.contains("<!doctype") {
        return Err(
            "Scanner backend returned HTML instead of an image (common with SANE's native 'escl' backend). Try disabling 'escl' in /etc/sane.d/dll.conf or using 'sane-airscan'."
                .to_string(),
        );
    }

    Err(
        "Scanner returned unrecognized image data (expected PNG, JPEG, TIFF, BMP, or WebP). Check your scanner backend or use Images to PDF."
            .to_string(),
    )
}

#[cfg(any(target_os = "linux", test))]
fn pick_preferred_sane_device(list_stdout: &str) -> Option<String> {
    let mut best: Option<(u8, String)> = None;
    for raw_line in list_stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('<') || line.ends_with('>') {
            continue;
        }
        let Some((backend, rest)) = line.split_once(':') else {
            continue;
        };
        if backend.is_empty()
            || rest.is_empty()
            || !backend
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            continue;
        }
        let lower = backend.to_ascii_lowercase();
        if lower == "http" || lower == "https" {
            continue;
        }
        let rank = match lower.as_str() {
            "airscan" => 0,
            "escl" => 2,
            "v4l" => 3,
            _ => 1,
        };
        let replace = match &best {
            None => true,
            Some((best_rank, _)) => rank < *best_rank,
        };
        if replace {
            best = Some((rank, line.to_string()));
        }
    }
    best.map(|(_, dev)| dev)
}

#[cfg(any(target_os = "windows", test))]
fn classify_scan_exit(code: Option<i32>, stderr: &str) -> Result<(), String> {
    let trimmed = stderr.trim();
    if code == Some(2) || trimmed.contains("NO_SCANNER") {
        return Err("NO_SCANNER".to_string());
    }
    if code == Some(3) || trimmed.contains("SCAN_CANCELED") {
        return Err("SCAN_CANCELED".to_string());
    }
    if code == Some(0) {
        return Ok(());
    }
    if trimmed.is_empty() {
        Err("Scanner failed to acquire an image.".to_string())
    } else {
        Err(trimmed.to_string())
    }
}

fn acquire_scanned_image() -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        let dir = crate::session_temp_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let seq = crate::next_temp_seq();
        let pid = std::process::id();
        let script_path = dir.join(format!("scan_{pid}_{seq}.ps1"));
        let out_base = dir.join(format!("scan_img_{pid}_{seq}"));
        std::fs::write(&script_path, WINDOWS_SCAN_SCRIPT).map_err(|e| e.to_string())?;
        let _script_guard = TempFileGuard(script_path.clone());

        let output = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-STA",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script_path)
            .arg(&out_base)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to start Windows scanner helper: {e}"))?;

        let stderr = String::from_utf8_lossy(&output.stderr);
        classify_scan_exit(output.status.code(), &stderr)?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let saved = stdout
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .ok_or_else(|| "Scanner did not return an output image path.".to_string())?;
        let img_path = PathBuf::from(saved);
        if !img_path.exists() {
            return Err("Scanner output image could not be found.".to_string());
        }
        let bytes = std::fs::read(&img_path).map_err(|e| e.to_string())?;
        let (valid_bytes, detected_ext) = extract_valid_image_bytes(&bytes)?;
        let current_ext = img_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        if current_ext.as_deref() != Some(detected_ext) || valid_bytes.len() != bytes.len() {
            let clean_path = dir.join(format!("scan_img_{pid}_{seq}_clean.{detected_ext}"));
            std::fs::write(&clean_path, valid_bytes).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&img_path);
            return Ok(clean_path);
        }
        Ok(img_path)
    }

    #[cfg(target_os = "linux")]
    {
        let dir = crate::session_temp_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let pid = std::process::id();
        let seq = crate::next_temp_seq();

        let preferred_device = std::process::Command::new("scanimage")
            .args(["-f", "%d%n"])
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout);
                pick_preferred_sane_device(&text)
            });

        let raw_path = dir.join(format!("scan_raw_{pid}_{seq}.png"));
        let _raw_guard = TempFileGuard(raw_path.clone());

        let mut cmd = std::process::Command::new("scanimage");
        if let Some(dev) = &preferred_device {
            cmd.arg("-d").arg(dev);
        }
        cmd.arg("--format=png").arg("--output-file").arg(&raw_path);

        let output = cmd.output().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "SCAN_NO_SANE".to_string()
            } else {
                format!("Failed to start scanimage: {e}")
            }
        })?;

        let raw_bytes = if output.status.success() && raw_path.exists() {
            std::fs::read(&raw_path).map_err(|e| e.to_string())?
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr_lower = stderr.to_ascii_lowercase();
            let missing_output_file_flag = stderr_lower.contains("output-file")
                && (stderr_lower.contains("unrecognized option")
                    || stderr_lower.contains("unknown option"));
            if missing_output_file_flag {
                let mut fallback = std::process::Command::new("scanimage");
                if let Some(dev) = &preferred_device {
                    fallback.arg("-d").arg(dev);
                }
                let fb_out = fallback
                    .arg("--format=png")
                    .output()
                    .map_err(|e| format!("Failed to start scanimage: {e}"))?;
                if !fb_out.status.success() {
                    let fb_err = String::from_utf8_lossy(&fb_out.stderr);
                    if fb_err.to_ascii_lowercase().contains("no sane devices") {
                        return Err("NO_SCANNER".to_string());
                    }
                    let msg = fb_err.trim();
                    return Err(if msg.is_empty() {
                        "Scanner failed to acquire an image.".to_string()
                    } else {
                        msg.to_string()
                    });
                }
                fb_out.stdout
            } else {
                if stderr_lower.contains("no sane devices") {
                    return Err("NO_SCANNER".to_string());
                }
                let msg = stderr.trim();
                return Err(if msg.is_empty() {
                    "Scanner failed to acquire an image.".to_string()
                } else {
                    msg.to_string()
                });
            }
        };

        let (valid_bytes, ext) = extract_valid_image_bytes(&raw_bytes)?;
        let out_path = dir.join(format!("scan_img_{pid}_{seq}.{ext}"));
        std::fs::write(&out_path, valid_bytes).map_err(|e| e.to_string())?;
        Ok(out_path)
    }

    #[cfg(target_os = "macos")]
    {
        Err("SCAN_MACOS_GUIDE".to_string())
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Err("SCAN_UNSUPPORTED".to_string())
    }
}

fn scan_to_pdf_sync() -> Result<String, String> {
    let img_path = acquire_scanned_image()?;
    let _img_guard = TempFileGuard(img_path.clone());

    let dir = crate::session_temp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out_pdf = dir.join(format!(
        "scan_{}_{}.pdf",
        std::process::id(),
        crate::next_temp_seq()
    ));
    images_to_pdf(&[img_path], &out_pdf).map_err(|e| e.to_string())?;
    Ok(out_pdf.to_string_lossy().to_string())
}

fn scan_insert_page_sync(input: &Path, after_page: u32, output: &Path) -> Result<u32, String> {
    let img_path = acquire_scanned_image()?;
    let _img_guard = TempFileGuard(img_path.clone());
    insert_file_pages_after(input, &img_path, after_page, output).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn cmd_scan_to_pdf() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(scan_to_pdf_sync)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn cmd_scan_insert_page(
    input: String,
    after_page: u32,
    output: String,
) -> Result<u32, String> {
    tauri::async_runtime::spawn_blocking(move || {
        scan_insert_page_sync(&PathBuf::from(input), after_page, &PathBuf::from(output))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_scan_exit_maps_codes_and_messages() {
        assert_eq!(classify_scan_exit(Some(0), ""), Ok(()));
        assert_eq!(
            classify_scan_exit(Some(2), ""),
            Err("NO_SCANNER".to_string())
        );
        assert_eq!(
            classify_scan_exit(Some(1), "NO_SCANNER"),
            Err("NO_SCANNER".to_string())
        );
        assert_eq!(
            classify_scan_exit(Some(3), ""),
            Err("SCAN_CANCELED".to_string())
        );
        assert_eq!(
            classify_scan_exit(Some(1), "SCAN_CANCELED"),
            Err("SCAN_CANCELED".to_string())
        );
        assert_eq!(
            classify_scan_exit(Some(1), "Device busy\r\n"),
            Err("Device busy".to_string())
        );
        assert!(classify_scan_exit(None, "").is_err());

        #[cfg(target_os = "windows")]
        {
            assert!(WINDOWS_SCAN_SCRIPT.contains("WIA.CommonDialog"));
            assert!(WINDOWS_SCAN_SCRIPT.contains("ShowAcquireImage"));
            assert!(WINDOWS_SCAN_SCRIPT.contains("WIA.DeviceManager"));
        }
    }

    #[test]
    fn extract_valid_image_bytes_validates_headers_recovers_prefixed_png_and_explains_html() {
        let mut png = Vec::from(PNG_MAGIC);
        png.extend_from_slice(b"\x00\x00\x00\x0dIHDR");
        png.extend_from_slice(PNG_IEND_CHUNK);
        assert_eq!(
            extract_valid_image_bytes(&png).unwrap(),
            (png.as_slice(), "png")
        );

        let jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        assert_eq!(
            extract_valid_image_bytes(&jpg).unwrap(),
            (jpg.as_slice(), "jpg")
        );

        let tiff_le = b"II*\0\x08\0\0\0";
        assert_eq!(extract_valid_image_bytes(tiff_le).unwrap().1, "tif");
        let tiff_be = b"MM\0*\0\0\0\x08";
        assert_eq!(extract_valid_image_bytes(tiff_be).unwrap().1, "tif");

        assert_eq!(extract_valid_image_bytes(b"BM\x36\0\0\0").unwrap().1, "bmp");
        assert_eq!(
            extract_valid_image_bytes(b"RIFF\x24\0\0\0WEBPVP8 ")
                .unwrap()
                .1,
            "webp"
        );
        assert_eq!(
            extract_valid_image_bytes(b"P6\n2 2\n255\n").unwrap().1,
            "pnm"
        );

        let mut polluted = b"<!DOCTYPE html><html><body>status</body></html>".to_vec();
        polluted.extend_from_slice(&png);
        assert_eq!(
            extract_valid_image_bytes(&polluted).unwrap(),
            (png.as_slice(), "png")
        );

        let html_err =
            extract_valid_image_bytes(b"<!DOCTYPE html><html>printer admin</html>").unwrap_err();
        assert!(html_err.contains("escl"), "{html_err}");
        assert!(html_err.contains("dll.conf"), "{html_err}");
        assert!(html_err.contains("airscan"), "{html_err}");

        let garbage_err = extract_valid_image_bytes(b"not an image at all").unwrap_err();
        assert!(
            garbage_err.contains("unrecognized image data"),
            "{garbage_err}"
        );
    }

    #[test]
    fn pick_preferred_sane_device_prefers_airscan_and_hpaio_over_escl_and_ignores_html() {
        let noisy_list = "\
<!DOCTYPE html>
<html><body>Printer Web UI</body></html>
https://192.168.1.50/eSCL/
v4l:/dev/video0
escl:http://192.168.1.50:80
hpaio:/net/HP_Color_LaserJet_MFP_M280nw?ip=192.168.1.50
airscan:e0:HP Color LaserJet MFP M280nw
";
        assert_eq!(
            pick_preferred_sane_device(noisy_list).as_deref(),
            Some("airscan:e0:HP Color LaserJet MFP M280nw")
        );

        let no_airscan = "\
escl:http://192.168.1.50:80
hpaio:/net/HP_Color_LaserJet_MFP_M280nw?ip=192.168.1.50
";
        assert_eq!(
            pick_preferred_sane_device(no_airscan).as_deref(),
            Some("hpaio:/net/HP_Color_LaserJet_MFP_M280nw?ip=192.168.1.50")
        );

        let only_escl = "<!DOCTYPE html>\n<html>\nescl:http://192.168.1.50:80\n";
        assert_eq!(
            pick_preferred_sane_device(only_escl).as_deref(),
            Some("escl:http://192.168.1.50:80")
        );

        assert_eq!(
            pick_preferred_sane_device("<html></html>\nhttps://x/y"),
            None
        );
    }
}
