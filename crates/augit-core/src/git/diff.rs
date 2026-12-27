//! 差异生成、差异文档与统一差异行模型。

use serde::{Deserialize, Serialize};

use super::repository::GitOperationFailureKind;

/// 文档换行风格。与文档模块的同名枚举保持同值，但 Git 领域独立导出，
/// 避免纯 Git 测试依赖尚未完成的文档服务。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitLineEndings {
    #[default]
    Unknown,
    None,
    Lf,
    CrLf,
    Cr,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffOptions {
    #[serde(default)]
    pub ignore_whitespace: bool,
    #[serde(default = "default_base_revision")]
    pub base_revision: String,
    #[serde(default)]
    pub target_revision: Option<String>,
}

fn default_base_revision() -> String {
    "HEAD".to_owned()
}

impl Default for GitDiffOptions {
    fn default() -> Self {
        Self {
            ignore_whitespace: false,
            base_revision: default_base_revision(),
            target_revision: None,
        }
    }
}

impl GitDiffOptions {
    pub fn is_revision_comparison(&self) -> bool {
        self.target_revision
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitDiffContentStatus {
    Ready,
    Binary,
    SideTooLarge,
    OutputTooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffDocument {
    pub status: GitDiffContentStatus,
    pub relative_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_relative_path: Option<String>,
    pub old_size: i64,
    pub new_size: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unified_patch: Option<String>,
    #[serde(default)]
    pub old_line_endings: GitLineEndings,
    #[serde(default)]
    pub new_line_endings: GitLineEndings,
}

impl GitDiffDocument {
    pub fn has_text_diff(&self) -> bool {
        self.status == GitDiffContentStatus::Ready && self.unified_patch.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document: Option<GitDiffDocument>,
}

impl GitDiffResult {
    pub fn success(document: GitDiffDocument) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            document: Some(document),
        }
    }

    pub fn failure(
        failure_kind: GitOperationFailureKind,
        error_message: impl Into<String>,
    ) -> Self {
        debug_assert_ne!(failure_kind, GitOperationFailureKind::None);
        Self {
            is_success: false,
            failure_kind,
            error_message: Some(error_message.into()),
            document: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitDiffLineKind {
    Metadata,
    HunkHeader,
    Context,
    Removed,
    Added,
    Modified,
    NoNewlineMarker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffLine {
    pub kind: GitDiffLineKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_line_number: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_line_number: Option<i32>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GitTextSpan {
    pub start: i32,
    pub length: i32,
}

impl GitTextSpan {
    pub fn new(start: i32, length: i32) -> Self {
        Self { start, length }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitSideBySideRow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_line_number: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    pub old_changes: Vec<GitTextSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_line_number: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_text: Option<String>,
    pub new_changes: Vec<GitTextSpan>,
    pub kind: GitDiffLineKind,
}
