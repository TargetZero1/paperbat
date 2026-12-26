#[cfg(not(target_os = "android"))]
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "android"))]
use sha2::{Digest, Sha256};
#[cfg(not(target_os = "android"))]
use std::io::Write;
#[cfg(not(target_os = "android"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "android"))]
use std::time::Duration;
#[cfg(not(target_os = "android"))]
use tauri::Emitter;

const REPO_RELEASES_LATEST: &str = "https://github.com/TargetZero1/paperbat/releases/latest";
#[cfg(not(target_os = "android"))]
const REPO_DOWNLOAD_BASE: &str = "https://github.com/TargetZero1/paperbat/releases/download/";
#[cfg(not(target_os = "android"))]
const REPO_API_TAG_BASE: &str = "https://api.github.com/repos/TargetZero1/paperbat/releases/tags/";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub install_mode: String,
    pub can_auto_install: bool,
}

#[cfg(not(target_os = "android"))]
#[derive(Debug, Clone, Serialize)]
struct UpdateProgress {
    stage: &'static str,
    downloaded: u64,
    total: Option<u64>,
}

#[cfg(not(target_os = "android"))]
#[derive(Deserialize)]
struct GhReleaseAsset {
    name: String,
    browser_download_url: String,
}

#[cfg(not(target_os = "android"))]
#[derive(Deserialize)]
struct GhRelease {
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GhReleaseAsset>,
}

pub fn cleanup_old_portable_binary() {
    #[cfg(not(target_os = "android"))]
    if let Ok(exe) = std::env::current_exe() {
        let old = PathBuf::from(format!("{}.old", exe.display()));
        if old.exists() {
            let _ = std::fs::remove_file(&old);
        }
    }
}

#[cfg(not(target_os = "android"))]
pub fn parse_semver(v: &str) -> Option<(u32, u32, u32)> {
    let clean = v
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

#[cfg(not(target_os = "android"))]
fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

#[cfg(not(target_os = "android"))]
fn detect_install_mode() -> &'static str {
    if cfg!(windows) {
        std::env::current_exe().map_or("portable", |exe| windows_install_mode(&exe))
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// Tells installs apart by what each installer leaves next to the app, so a custom install
/// folder is recognised too. The path checks are a fallback for a missing uninstaller.
#[cfg(not(target_os = "android"))]
fn windows_install_mode(exe: &Path) -> &'static str {
    let name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.contains("portable") {
        return "portable";
    }
    if let Some(dir) = exe.parent() {
        if dir.join("uninstall.exe").is_file() {
            return "nsis";
        }
        if dir.join("Uninstall Paperbat.lnk").is_file() {
            return "msi";
        }
    }
    let path = exe.to_string_lossy().to_ascii_lowercase();
    if path.contains("\\program files\\") {
        "msi"
    } else if path.contains("\\appdata\\local\\paperbat\\")
        || path.contains("\\appdata\\local\\programs\\paperbat\\")
    {
        "nsis"
    } else {
        "portable"
    }
}

/// Documents to open again after an update, written just before the app closes.
#[cfg(windows)]
fn reopen_list_path() -> PathBuf {
    std::env::temp_dir().join("paperbat-reopen.json")
}

/// Returns the documents that were open when an update closed the app, once.
pub fn take_reopen_files() -> Vec<String> {
    #[cfg(windows)]
    {
        let list = reopen_list_path();
        let Ok(raw) = std::fs::read(&list) else {
            return Vec::new();
        };
        let _ = std::fs::remove_file(&list);
        let files: Vec<String> = serde_json::from_slice(&raw).unwrap_or_default();
        files
            .into_iter()
            .filter(|f| Path::new(f).is_file())
            .collect()
    }
    #[cfg(not(windows))]
    Vec::new()
}

/// Command that upgrades the existing install without showing the setup wizard, then
/// starts Paperbat again. Both installers reuse the folder of the current install.
#[cfg(windows)]
fn in_place_installer(installer: &Path) -> std::process::Command {
    let is_msi = installer
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("msi"));
    if is_msi {
        let mut cmd = std::process::Command::new("msiexec.exe");
        cmd.arg("/i")
            .arg(installer)
            .args(["/passive", "/promptrestart", "AUTOLAUNCHAPP=True"]);
        cmd
    } else {
        // /P: progress bar only, /UPDATE: keep install and shortcuts as they are, /R: relaunch.
        let mut cmd = std::process::Command::new(installer);
        cmd.args(["/P", "/UPDATE", "/R"]);
        cmd
    }
}

#[cfg(not(target_os = "android"))]
fn safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(not(target_os = "android"))]
fn build_client() -> Result<reqwest::Client, String> {
    let ua = format!("Paperbat/{}", env!("CARGO_PKG_VERSION"));
    reqwest::Client::builder()
        .user_agent(ua)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

#[cfg(not(target_os = "android"))]
fn find_expected_sha256(sums_text: &str, asset_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(file) = parts.next() else {
            continue;
        };
        let clean_file = file.trim_start_matches('*');
        if clean_file.eq_ignore_ascii_case(asset_name)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

#[cfg(not(target_os = "android"))]
fn preferred_asset_for_mode(mode: &str, version: &str) -> Option<String> {
    match mode {
        "nsis" => Some(format!("Paperbat_{version}_x64-setup.exe")),
        "msi" => Some(format!("Paperbat_{version}_x64_en-US.msi")),
        "portable" => Some("Paperbat-Portable.exe".to_string()),
        _ => None,
    }
}

/// Releases carry one disk image per processor: `..._aarch64.dmg` and `..._x64.dmg`.
#[cfg(not(target_os = "android"))]
fn dmg_matches_arch(name: &str, arch: &str) -> bool {
    let suffix = if arch == "aarch64" {
        "_aarch64.dmg"
    } else {
        "_x64.dmg"
    };
    name.ends_with(suffix)
}

#[cfg(target_os = "android")]
#[tauri::command]
pub async fn cmd_check_for_updates() -> Result<UpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    Ok(UpdateInfo {
        current_version: current.clone(),
        latest_version: current,
        update_available: false,
        release_url: REPO_RELEASES_LATEST.to_string(),
        release_notes: String::new(),
        asset_name: None,
        asset_url: None,
        install_mode: "android".to_string(),
        can_auto_install: false,
    })
}

fn validate_external_url(raw: &str) -> Result<String, String> {
    let parsed = url::Url::parse(raw.trim()).map_err(|_| {
        "External links are restricted to TargetZero1/paperbat on GitHub.".to_string()
    })?;
    if parsed.scheme() != "https"
        || parsed.host_str() != Some("github.com")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || !(parsed.path() == "/TargetZero1/paperbat"
            || parsed.path().starts_with("/TargetZero1/paperbat/"))
    {
        return Err(
            "External links are restricted to TargetZero1/paperbat on GitHub.".to_string(),
        );
    }
    Ok(parsed.into())
}

#[cfg(not(target_os = "android"))]
#[tauri::command]
pub async fn cmd_check_for_updates() -> Result<UpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let client = build_client()?;

    // Follow redirect on /releases/latest first so version checks avoid GitHub API rate limits.
    let head_resp = client
        .get(REPO_RELEASES_LATEST)
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub Releases: {e}"))?;

    let final_url = validate_external_url(head_resp.url().as_str())
        .map_err(|_| "Unexpected redirect target from GitHub Releases.".to_string())?;
    let tag = final_url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("latest"))
        .ok_or_else(|| "Could not determine latest release tag.".to_string())?
        .to_string();

    let latest = tag.trim_start_matches(['v', 'V']).to_string();
    let mode = detect_install_mode().to_string();
    let update_available = is_newer(&latest, &current);

    let mut release_notes = String::new();
    let mut asset_name: Option<String> = None;
    let mut asset_url: Option<String> = None;

    let api_url = format!("{REPO_API_TAG_BASE}{tag}");
    if let Ok(resp) = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        && resp.status().is_success()
        && let Ok(rel) = resp.json::<GhRelease>().await
    {
        release_notes = rel.body.unwrap_or_default();
        if let Some(target_name) = preferred_asset_for_mode(&mode, &latest)
            && let Some(found) = rel
                .assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(&target_name))
        {
            asset_name = Some(found.name.clone());
            asset_url = Some(found.browser_download_url.clone());
        } else if mode == "linux"
            && let Some(found) = rel
                .assets
                .iter()
                .find(|a| a.name.ends_with(".AppImage") || a.name.ends_with(".deb"))
        {
            asset_name = Some(found.name.clone());
            asset_url = Some(found.browser_download_url.clone());
        } else if mode == "macos"
            && let Some(found) = rel
                .assets
                .iter()
                .find(|a| dmg_matches_arch(&a.name, std::env::consts::ARCH))
        {
            asset_name = Some(found.name.clone());
            asset_url = Some(found.browser_download_url.clone());
        }
    }

    if asset_name.is_none()
        && let Some(fallback_name) = preferred_asset_for_mode(&mode, &latest)
    {
        asset_url = Some(format!("{REPO_DOWNLOAD_BASE}{tag}/{fallback_name}"));
        asset_name = Some(fallback_name);
    }

    let can_auto_install = cfg!(windows)
        && update_available
        && asset_name.is_some()
        && asset_url
            .as_deref()
            .is_some_and(|u| u.starts_with(REPO_DOWNLOAD_BASE));

    Ok(UpdateInfo {
        current_version: current,
        latest_version: latest,
        update_available,
        release_url: final_url,
        release_notes,
        asset_name,
        asset_url,
        install_mode: mode,
        can_auto_install,
    })
}

#[cfg(target_os = "android")]
#[tauri::command]
pub async fn cmd_download_and_install_update(
    _app: tauri::AppHandle,
    _version: String,
    _asset_name: String,
    _asset_url: String,
    _reopen: Vec<String>,
) -> Result<String, String> {
    Err("Install Android updates directly from GitHub Releases APK.".to_string())
}

#[cfg(not(target_os = "android"))]
#[tauri::command]
pub async fn cmd_download_and_install_update(
    app: tauri::AppHandle,
    version: String,
    asset_name: String,
    asset_url: String,
    reopen: Vec<String>,
) -> Result<String, String> {
    if parse_semver(&version).is_none() {
        return Err("Invalid target version.".to_string());
    }
    if !safe_asset_name(&asset_name) {
        return Err("Invalid update asset name.".to_string());
    }
    if !asset_url.starts_with(REPO_DOWNLOAD_BASE) {
        return Err("Update URL is not from TargetZero1/paperbat releases.".to_string());
    }

    let tag = format!("v{}", version.trim_start_matches(['v', 'V']));
    let sums_url = format!("{REPO_DOWNLOAD_BASE}{tag}/SHA256SUMS.txt");
    let client = build_client()?;

    let _ = app.emit(
        "update-progress",
        UpdateProgress {
            stage: "verifying_manifest",
            downloaded: 0,
            total: None,
        },
    );

    let sums_resp = client
        .get(&sums_url)
        .send()
        .await
        .map_err(|e| format!("Failed to fetch SHA256SUMS.txt: {e}"))?;
    if !sums_resp.status().is_success() {
        return Err(format!(
            "SHA256SUMS.txt unavailable (HTTP {})",
            sums_resp.status()
        ));
    }
    let sums_text = sums_resp
        .text()
        .await
        .map_err(|e| format!("Failed to read SHA256SUMS.txt: {e}"))?;
    let expected_hash = find_expected_sha256(&sums_text, &asset_name)
        .ok_or_else(|| format!("Checksum entry missing for {asset_name} in SHA256SUMS.txt"))?;

    let resp = client
        .get(&asset_url)
        .send()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download returned HTTP {}", resp.status()));
    }
    let total = resp.content_length();

    let update_dir = std::env::temp_dir().join(format!("paperbat-update-{tag}"));
    std::fs::create_dir_all(&update_dir).map_err(|e| e.to_string())?;
    let dest = update_dir.join(&asset_name);

    let mut file = std::fs::File::create(&dest).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut stream = resp.bytes_stream();

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| {
            let _ = std::fs::remove_file(&dest);
            format!("Download interrupted: {e}")
        })?;
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(|e| {
            let _ = std::fs::remove_file(&dest);
            e.to_string()
        })?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        let _ = app.emit(
            "update-progress",
            UpdateProgress {
                stage: "downloading",
                downloaded,
                total,
            },
        );
    }
    file.flush().map_err(|e| e.to_string())?;
    drop(file);

    let actual_hash = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if actual_hash != expected_hash {
        let _ = std::fs::remove_file(&dest);
        return Err(format!(
            "SHA-256 verification failed for {asset_name}. Update aborted."
        ));
    }

    let _ = app.emit(
        "update-progress",
        UpdateProgress {
            stage: "verified",
            downloaded,
            total: Some(downloaded),
        },
    );

    #[cfg(windows)]
    {
        // Losing this list only means the documents are not reopened, so it never stops an update.
        if let Ok(json) = serde_json::to_vec(&reopen) {
            let _ = std::fs::write(reopen_list_path(), json);
        }
        let result = apply_windows_update(&app, &dest, &asset_name);
        if result.is_err() {
            let _ = std::fs::remove_file(reopen_list_path());
        }
        result
    }

    #[cfg(not(windows))]
    {
        let _ = reopen;
        Ok(dest.to_string_lossy().to_string())
    }
}

/// Installs the verified download over the running app, then closes this instance.
#[cfg(windows)]
fn apply_windows_update(
    app: &tauri::AppHandle,
    dest: &Path,
    asset_name: &str,
) -> Result<String, String> {
    if detect_install_mode() == "portable"
        && asset_name.eq_ignore_ascii_case("Paperbat-Portable.exe")
    {
        let cur_exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let old_exe = PathBuf::from(format!("{}.old", cur_exe.display()));
        if old_exe.exists() {
            let _ = std::fs::remove_file(&old_exe);
        }
        std::fs::rename(&cur_exe, &old_exe)
            .map_err(|e| format!("Could not replace running executable: {e}"))?;
        if let Err(e) = std::fs::copy(dest, &cur_exe) {
            let _ = std::fs::rename(&old_exe, &cur_exe);
            return Err(format!("Could not copy verified update into place: {e}"));
        }
        // Without this the new process would hand over to this one and quit.
        tauri_plugin_single_instance::destroy(app);
        std::process::Command::new(&cur_exe)
            .spawn()
            .map_err(|e| format!("Updated binary copied, but relaunch failed: {e}"))?;
        crate::cleanup_session_temp();
        app.exit(0);
        return Ok("installed".to_string());
    }

    in_place_installer(dest)
        .spawn()
        .map_err(|e| format!("Verified installer could not be launched: {e}"))?;
    crate::cleanup_session_temp();
    app.exit(0);
    Ok("launched_installer".to_string())
}

#[tauri::command]
pub fn cmd_open_external_url(url: String) -> Result<(), String> {
    let validated = validate_external_url(&url)?;

    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(&validated)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&validated)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&validated)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "android")]
    {
        let _ = validated;
    }
    Ok(())
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::{
        dmg_matches_arch, preferred_asset_for_mode, validate_external_url, windows_install_mode,
    };

    #[test]
    fn detects_install_kind_from_files_next_to_the_app() {
        let dir = std::env::temp_dir().join(format!("paperbat-mode-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("paperbat-desktop.exe");
        assert_eq!(windows_install_mode(&exe), "portable");

        let msi_marker = dir.join("Uninstall Paperbat.lnk");
        std::fs::write(&msi_marker, b"").unwrap();
        assert_eq!(windows_install_mode(&exe), "msi");

        std::fs::write(dir.join("uninstall.exe"), b"").unwrap();
        assert_eq!(windows_install_mode(&exe), "nsis");
        assert_eq!(
            windows_install_mode(&dir.join("Paperbat-Portable.exe")),
            "portable"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_install_kind_downloads_its_own_package() {
        let asset = |mode| preferred_asset_for_mode(mode, "1.2.0");
        assert_eq!(asset("nsis").unwrap(), "Paperbat_1.2.0_x64-setup.exe");
        assert_eq!(asset("msi").unwrap(), "Paperbat_1.2.0_x64_en-US.msi");
        assert_eq!(asset("portable").unwrap(), "Paperbat-Portable.exe");
    }

    #[cfg(windows)]
    #[test]
    fn installers_run_without_the_setup_wizard() {
        let args = |file: &str| -> Vec<String> {
            super::in_place_installer(std::path::Path::new(file))
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(args("setup.exe"), ["/P", "/UPDATE", "/R"]);
        assert_eq!(
            args("app.msi"),
            [
                "/i",
                "app.msi",
                "/passive",
                "/promptrestart",
                "AUTOLAUNCHAPP=True"
            ]
        );
    }

    #[test]
    fn picks_the_disk_image_for_this_processor() {
        let assets = ["Paperbat_1.2.0_aarch64.dmg", "Paperbat_1.2.0_x64.dmg"];
        let pick = |arch| assets.iter().find(|a| dmg_matches_arch(a, arch)).copied();
        assert_eq!(pick("aarch64"), Some(assets[0]));
        assert_eq!(pick("x86_64"), Some(assets[1]));
        assert!(!dmg_matches_arch("Paperbat-Portable.exe", "x86_64"));
    }

    #[test]
    fn validate_external_url_allows_only_paperbat_github_https() {
        for allowed in [
            "https://github.com/TargetZero1/paperbat",
            "  https://github.com/TargetZero1/paperbat/releases/latest  ",
            "https://github.com/TargetZero1/paperbat/issues/15",
        ] {
            assert!(
                validate_external_url(allowed).is_ok(),
                "expected allowed: {allowed}"
            );
        }
        for rejected in [
            "http://github.com/TargetZero1/paperbat",
            "https://github.com/TargetZero1/paperbat.evil.com",
            "https://github.com/TargetZero1/paperbat@evil.com",
            "https://user@github.com/TargetZero1/paperbat",
            "https://github.com:8443/TargetZero1/paperbat",
            "https://github.com/TargetZero1/paperbat/../other/repo",
            "https://evil.com/TargetZero1/paperbat",
            "javascript:alert(1)",
        ] {
            assert!(
                validate_external_url(rejected).is_err(),
                "expected rejected: {rejected}"
            );
        }
    }
}
