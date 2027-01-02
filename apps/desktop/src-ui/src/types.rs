use crate::tauri_api::PdfMetadata;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentFileEntry {
    pub path: String,
    pub name: String,
    pub pages: u32,
    pub size_bytes: u64,
    pub opened_at: String,
    pub starred: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenTab {
    pub id: String,
    /// Name the user gave the tab; the file on disk keeps its own name.
    pub custom_title: Option<String>,
    pub original_path: String,
    /// Working file path that was most recently written to disk, so Undo/Redo
    /// after Save knows whether the current state still matches the saved file.
    pub last_saved_path: Option<String>,
    /// Unapplied page reorder/rotate/delete changes waiting to be written.
    pub pending_page_transforms: Option<Vec<crate::tauri_api::PageTransform>>,
    pub meta: PdfMetadata,
    pub undo_stack: Vec<String>,
    pub redo_stack: Vec<String>,
    pub dirty: bool,
    pub initial_tool: Option<String>,
    pub initial_tool_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedEdit {
    pub tab_id: String,
    pub source_path: String,
    pub new_path: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedSignature {
    pub tab_id: String,
    pub source_path: String,
    pub new_path: String,
    pub dest: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrganizeGridItem {
    pub id: String,
    pub source_page: u32,
    pub rotate_delta: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusKind {
    Idle,
    Ok,
    Err,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMsg {
    pub kind: StatusKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSessionTab {
    pub original_path: String,
    pub working_path: String,
    pub file_name: String,
    pub dirty: bool,
    #[serde(default)]
    pub custom_title: Option<String>,
}
