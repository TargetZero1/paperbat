use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_paperbat"))
        .args(args)
        .output()
        .unwrap()
}

fn extract_text(pdf: &Path) -> String {
    let out = run_cli(&["text", pdf.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "paperbat text failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn cli_text_blocks_edit_delete_replace_and_hyphen_values() {
    let dir = TempDir::new("paperbat-cli-text-edit");
    let sample = dir.path().join("sample.pdf");
    let edited = dir.path().join("edited.pdf");
    let deleted = dir.path().join("deleted.pdf");
    let replaced = dir.path().join("replaced.pdf");
    let added = dir.path().join("added.pdf");

    // 1. Generate a sample PDF.
    let sample_out = run_cli(&["sample", "-o", sample.to_str().unwrap()]);
    assert!(
        sample_out.status.success(),
        "paperbat sample failed: {}",
        String::from_utf8_lossy(&sample_out.stderr)
    );

    // 2. List editable text blocks on page 1 as JSON.
    let blocks_out = run_cli(&["text-blocks", sample.to_str().unwrap(), "--page", "1"]);
    assert!(
        blocks_out.status.success(),
        "paperbat text-blocks failed: {}",
        String::from_utf8_lossy(&blocks_out.stderr)
    );
    let blocks_json = String::from_utf8(blocks_out.stdout).unwrap();
    let blocks: Vec<serde_json::Value> = serde_json::from_str(&blocks_json).unwrap();
    assert!(
        !blocks.is_empty(),
        "expected non-empty text blocks on sample page 1"
    );

    let first = &blocks[0];
    let op_index = first["op_index"]
        .as_u64()
        .expect("block must include integer op_index")
        .to_string();
    let original_text = first["text"]
        .as_str()
        .expect("block must include string text")
        .to_string();
    assert!(
        !original_text.trim().is_empty(),
        "expected non-empty block text"
    );

    // Pick a single non-whitespace token from the first line for replace-text.
    let find_token = original_text
        .split_whitespace()
        .find(|t| t.len() >= 3 && t.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_else(|| original_text.split_whitespace().next().unwrap())
        .to_string();

    // 3. Edit block in place with a leading hyphen value.
    let edit_out = run_cli(&[
        "edit-text",
        sample.to_str().unwrap(),
        "--page",
        "1",
        "--block",
        &op_index,
        "--text",
        "-hyphen-edited",
        "-o",
        edited.to_str().unwrap(),
    ]);
    assert!(
        edit_out.status.success(),
        "paperbat edit-text failed: {}",
        String::from_utf8_lossy(&edit_out.stderr)
    );
    let edited_text = extract_text(&edited);
    assert!(
        edited_text.contains("-hyphen-edited"),
        "expected edited text to contain -hyphen-edited, got:\n{edited_text}"
    );

    // 4. Re-list blocks on the edited PDF and delete the edited line by passing an empty string.
    let edited_blocks_out = run_cli(&["text-blocks", edited.to_str().unwrap(), "--page", "1"]);
    assert!(
        edited_blocks_out.status.success(),
        "paperbat text-blocks on edited pdf failed: {}",
        String::from_utf8_lossy(&edited_blocks_out.stderr)
    );
    let edited_blocks: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8(edited_blocks_out.stdout).unwrap()).unwrap();
    let edited_op_index = edited_blocks
        .iter()
        .find(|b| {
            b["text"]
                .as_str()
                .is_some_and(|t| t.contains("-hyphen-edited"))
        })
        .expect("edited line must appear in text-blocks")["op_index"]
        .as_u64()
        .expect("edited block must include integer op_index")
        .to_string();

    let del_out = run_cli(&[
        "edit-text",
        edited.to_str().unwrap(),
        "--page",
        "1",
        "--block",
        &edited_op_index,
        "--text",
        "",
        "-o",
        deleted.to_str().unwrap(),
    ]);
    assert!(
        del_out.status.success(),
        "paperbat edit-text delete failed: {}",
        String::from_utf8_lossy(&del_out.stderr)
    );
    let deleted_text = extract_text(&deleted);
    assert!(
        !deleted_text.contains("-hyphen-edited"),
        "expected deleted line to be removed, got:\n{deleted_text}"
    );

    // 5. Find and replace scoped to page 1 with a leading hyphen replacement.
    let rep_out = run_cli(&[
        "replace-text",
        sample.to_str().unwrap(),
        "--find",
        &find_token,
        "--replace",
        "-replaced-token",
        "--page",
        "1",
        "-o",
        replaced.to_str().unwrap(),
    ]);
    assert!(
        rep_out.status.success(),
        "paperbat replace-text failed: {}",
        String::from_utf8_lossy(&rep_out.stderr)
    );
    let rep_stdout = String::from_utf8(rep_out.stdout).unwrap();
    assert!(
        rep_stdout.contains("Replaced "),
        "unexpected replace-text output: {rep_stdout}"
    );
    let replaced_text = extract_text(&replaced);
    assert!(
        replaced_text.contains("-replaced-token"),
        "expected replaced text to contain -replaced-token, got:\n{replaced_text}"
    );

    // 6. add-text accepts a leading hyphen value.
    let add_out = run_cli(&[
        "add-text",
        sample.to_str().unwrap(),
        "--text",
        "-added-hyphen",
        "-o",
        added.to_str().unwrap(),
    ]);
    assert!(
        add_out.status.success(),
        "paperbat add-text failed: {}",
        String::from_utf8_lossy(&add_out.stderr)
    );
    let added_text = extract_text(&added);
    assert!(
        added_text.contains("-added-hyphen"),
        "expected added text to contain -added-hyphen, got:\n{added_text}"
    );

    // 7. Out-of-range page returns a non-zero exit code.
    let oob_out = run_cli(&["text-blocks", sample.to_str().unwrap(), "--page", "99"]);
    assert!(
        !oob_out.status.success(),
        "expected text-blocks --page 99 to fail"
    );
}
