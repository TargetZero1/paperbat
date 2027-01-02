//! Optional external Word engine for .docx -> PDF conversion.
//!
//! Route 1 from issue #84: when the user explicitly enables it and
//! LibreOffice or Microsoft Word is already installed, that engine
//! renders the document for exact layout. Detection only checks for
//! executable files; nothing is launched until the user converts with
//! the toggle on. The built-in pure-Rust converter stays the default
//! and the fallback.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    LibreOffice,
    MicrosoftWord,
}

impl EngineKind {
    pub fn label(self) -> &'static str {
        match self {
            EngineKind::LibreOffice => "LibreOffice",
            EngineKind::MicrosoftWord => "Microsoft Word",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DetectedEngine {
    pub kind: EngineKind,
    pub exe: PathBuf,
}

/// Candidate executable locations, in preference order. Pure data so
/// detection can be unit-tested with fake files.
pub fn candidate_paths() -> Vec<(EngineKind, PathBuf)> {
    let mut out: Vec<(EngineKind, PathBuf)> = Vec::new();
    // PATH lookup first (Linux packages, macOS/Homebrew, Windows PATH).
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["soffice", "libreoffice", "soffice.exe"] {
                out.push((EngineKind::LibreOffice, dir.join(name)));
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        for root in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = std::env::var_os(root) {
                let base = PathBuf::from(base);
                out.push((
                    EngineKind::LibreOffice,
                    base.join("LibreOffice/program/soffice.exe"),
                ));
                for office in [
                    "Microsoft Office/root/Office16/WINWORD.EXE",
                    "Microsoft Office/Office16/WINWORD.EXE",
                    "Microsoft Office/root/Office15/WINWORD.EXE",
                ] {
                    out.push((EngineKind::MicrosoftWord, base.join(office)));
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        out.push((
            EngineKind::LibreOffice,
            PathBuf::from("/Applications/LibreOffice.app/Contents/MacOS/soffice"),
        ));
        out.push((
            EngineKind::MicrosoftWord,
            PathBuf::from("/Applications/Microsoft Word.app/Contents/MacOS/Microsoft Word"),
        ));
    }
    #[cfg(target_os = "linux")]
    {
        for p in [
            "/usr/bin/soffice",
            "/usr/bin/libreoffice",
            "/usr/lib/libreoffice/program/soffice",
            "/snap/bin/libreoffice",
            "/var/lib/flatpak/exports/bin/org.libreoffice.LibreOffice",
        ] {
            out.push((EngineKind::LibreOffice, PathBuf::from(p)));
        }
    }
    out
}

/// First existing candidate per engine kind; never launches anything.
pub fn detect_in(candidates: &[(EngineKind, PathBuf)]) -> Vec<DetectedEngine> {
    let mut found: Vec<DetectedEngine> = Vec::new();
    for (kind, exe) in candidates {
        if exe.is_file() && !found.iter().any(|e| e.kind == *kind) {
            found.push(DetectedEngine {
                kind: *kind,
                exe: exe.clone(),
            });
        }
    }
    found
}

pub fn detect() -> Vec<DetectedEngine> {
    detect_in(&candidate_paths())
}

fn wait_with_timeout(
    child: &mut Child,
    timeout: Duration,
) -> Result<std::process::ExitStatus, String> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "external engine timed out after {}s",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Result<Self, String> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "paperbat-word-engine-{tag}-{}-{seq}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(Self(dir))
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn libreoffice_profile_arg(profile_dir: &Path) -> String {
    let s = profile_dir.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("-env:UserInstallation=file://{s}")
    } else {
        format!("-env:UserInstallation=file:///{s}")
    }
}

/// Convert with an external engine into `output`. Temp files live in a
/// private temp dir that is always removed, success or failure.
pub fn convert_external(
    engine: &DetectedEngine,
    input: &Path,
    output: &Path,
    timeout: Duration,
) -> Result<(), String> {
    let tmp = TempDir::new(engine.kind.label())?;
    let profile_dir = tmp.0.join("lo-profile");
    let mut cmd = match engine.kind {
        EngineKind::LibreOffice => {
            let mut c = Command::new(&engine.exe);
            c.arg(libreoffice_profile_arg(&profile_dir))
                .args([
                    "--headless",
                    "--norestore",
                    "--convert-to",
                    "pdf",
                    "--outdir",
                ])
                .arg(&tmp.0)
                .arg(input);
            c
        }
        EngineKind::MicrosoftWord => {
            // Word has no CLI converter; drive it through COM in a
            // hidden PowerShell (or osascript argv on macOS), writing
            // straight to a temp PDF.
            let tmp_pdf = tmp.0.join("converted.pdf");
            #[cfg(not(target_os = "macos"))]
            let script = "$ErrorActionPreference='Stop'; $w=$null; $d=$null; \
                 try { $w=New-Object -ComObject Word.Application; $w.Visible=$false; $w.DisplayAlerts=0; \
                 $d=$w.Documents.Open($env:PAPERBAT_WORD_INPUT, $false, $true); \
                 $d.ExportAsFixedFormat($env:PAPERBAT_WORD_OUTPUT, 17) } \
                 finally { if ($null -ne $d) { $d.Close($false) }; if ($null -ne $w) { $w.Quit() } }";
            #[cfg(target_os = "macos")]
            let c = {
                let script = "on run argv\n\
                    set inPath to POSIX file (item 1 of argv)\n\
                    set outPath to POSIX file (item 2 of argv)\n\
                    tell application \"Microsoft Word\"\n\
                        set d to open inPath read only true\n\
                        save as d file name outPath file format format PDF\n\
                        close d saving no\n\
                    end tell\n\
                end run";
                let mut c = Command::new("osascript");
                c.args(["-e", script, "--"]).arg(input).arg(&tmp_pdf);
                c
            };
            #[cfg(not(target_os = "macos"))]
            let mut c = Command::new("powershell.exe");
            #[cfg(not(target_os = "macos"))]
            c.env("PAPERBAT_WORD_INPUT", input)
                .env("PAPERBAT_WORD_OUTPUT", &tmp_pdf)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    script,
                ]);
            c
        }
    };
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", engine.kind.label()))?;
    let status = wait_with_timeout(&mut child, timeout)?;
    if !status.success() {
        return Err(format!(
            "{} exited with status {status}",
            engine.kind.label()
        ));
    }
    let produced = match engine.kind {
        EngineKind::LibreOffice => {
            let stem = input.file_stem().unwrap_or_default().to_string_lossy();
            tmp.0.join(format!("{stem}.pdf"))
        }
        EngineKind::MicrosoftWord => tmp.0.join("converted.pdf"),
    };
    if !produced.is_file() {
        return Err(format!("{} produced no PDF", engine.kind.label()));
    }
    std::fs::copy(&produced, output).map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WordConvertResult {
    pub pages: u32,
    /// "builtin", "LibreOffice", or "Microsoft Word".
    pub engine: String,
    /// Set when the external engine was requested but failed and the
    /// built-in converter produced the file instead.
    pub fallback_reason: Option<String>,
}

/// Convert honouring the user's explicit toggle. `builtin` and
/// `count_pages` are injected so fallback/cleanup are unit-testable
/// with fake engines.
pub fn convert_with_fallback<F, C>(
    input: &Path,
    output: &Path,
    prefer_external: bool,
    engines: &[DetectedEngine],
    timeout: Duration,
    builtin: F,
    count_pages: C,
) -> Result<WordConvertResult, String>
where
    F: Fn(&Path, &Path) -> Result<u32, String>,
    C: Fn(&Path) -> u32,
{
    if prefer_external {
        if let Some(engine) = engines.first() {
            match convert_external(engine, input, output, timeout) {
                Ok(()) => {
                    return Ok(WordConvertResult {
                        pages: count_pages(output),
                        engine: engine.kind.label().to_string(),
                        fallback_reason: None,
                    });
                }
                Err(reason) => {
                    let pages = builtin(input, output)?;
                    return Ok(WordConvertResult {
                        pages,
                        engine: "builtin".to_string(),
                        fallback_reason: Some(reason),
                    });
                }
            }
        }
        let pages = builtin(input, output)?;
        return Ok(WordConvertResult {
            pages,
            engine: "builtin".to_string(),
            fallback_reason: Some(
                "no LibreOffice or Microsoft Word installation was found".to_string(),
            ),
        });
    }
    let pages = builtin(input, output)?;
    Ok(WordConvertResult {
        pages,
        engine: "builtin".to_string(),
        fallback_reason: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn fake_exe(dir: &Path, name: &str, script: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn detection_finds_first_existing_per_kind_without_launching() {
        let dir = std::env::temp_dir().join(format!("pb-detect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lo = fake_exe(&dir, "soffice", "#!/bin/sh\nexit 99\n");
        let candidates = vec![
            (EngineKind::LibreOffice, dir.join("missing")),
            (EngineKind::LibreOffice, lo.clone()),
            (EngineKind::MicrosoftWord, dir.join("missing-word")),
        ];
        let found = detect_in(&candidates);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].exe, lo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn external_success_fallback_and_cleanup() {
        let _guard = SERIAL.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("pb-engine-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("doc.docx");
        std::fs::write(&input, b"fake").unwrap();
        let output = dir.join("out.pdf");
        // Fake LibreOffice: writes <stem>.pdf into the --outdir value.
        let ok = fake_exe(
            &dir,
            "soffice-ok",
            "#!/bin/sh\nout=\"\"; prev=\"\"; for a in \"$@\"; do if [ \"$prev\" = \"--outdir\" ]; then out=\"$a\"; fi; prev=\"$a\"; done\nprintf '%%PDF-fake' > \"$out/doc.pdf\"\n",
        );
        let engines = vec![DetectedEngine {
            kind: EngineKind::LibreOffice,
            exe: ok,
        }];
        let builtin = |_: &Path, o: &Path| {
            std::fs::write(o, b"builtin").unwrap();
            Ok(3)
        };
        let r = convert_with_fallback(
            &input,
            &output,
            true,
            &engines,
            Duration::from_secs(10),
            builtin,
            |_| 7,
        )
        .unwrap();
        assert_eq!(r.engine, "LibreOffice");
        assert_eq!(r.pages, 7);
        assert!(r.fallback_reason.is_none());
        assert_eq!(std::fs::read(&output).unwrap(), b"%PDF-fake");

        // Failing engine falls back to builtin with a reason.
        let bad = fake_exe(&dir, "soffice-bad", "#!/bin/sh\nexit 1\n");
        let engines = vec![DetectedEngine {
            kind: EngineKind::LibreOffice,
            exe: bad,
        }];
        let r = convert_with_fallback(
            &input,
            &output,
            true,
            &engines,
            Duration::from_secs(10),
            builtin,
            |_| 7,
        )
        .unwrap();
        assert_eq!(r.engine, "builtin");
        assert_eq!(r.pages, 3);
        assert!(r.fallback_reason.is_some());
        assert_eq!(std::fs::read(&output).unwrap(), b"builtin");

        // Toggle off never touches the external engine.
        let r = convert_with_fallback(
            &input,
            &output,
            false,
            &engines,
            Duration::from_secs(10),
            builtin,
            |_| 7,
        )
        .unwrap();
        assert_eq!(r.engine, "builtin");
        assert!(r.fallback_reason.is_none());

        // No temp dirs left behind.
        let leftovers: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name().to_string_lossy().starts_with(&format!(
                    "paperbat-word-engine-LibreOffice-{}-",
                    std::process::id()
                ))
            })
            .collect();
        assert!(leftovers.is_empty(), "temp dirs leaked: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_engine_and_falls_back() {
        let _guard = SERIAL.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("pb-timeout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("doc.docx");
        std::fs::write(&input, b"fake").unwrap();
        let output = dir.join("out.pdf");
        let slow = fake_exe(&dir, "soffice-slow", "#!/bin/sh\nsleep 30\n");
        let engines = vec![DetectedEngine {
            kind: EngineKind::LibreOffice,
            exe: slow,
        }];
        let r = convert_with_fallback(
            &input,
            &output,
            true,
            &engines,
            Duration::from_millis(300),
            |_: &Path, o: &Path| {
                std::fs::write(o, b"builtin").unwrap();
                Ok(1)
            },
            |_| 1,
        )
        .unwrap();
        assert_eq!(r.engine, "builtin");
        assert!(r.fallback_reason.unwrap().contains("timed out"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
