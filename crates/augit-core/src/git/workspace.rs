//! Stash、Reset、Rollback 与 Worktree 模型。

use serde::{Deserialize, Serialize};

use super::history::GitComparisonDocument;
use super::repository::GitOperationFailureKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitResetMode {
    Soft,
    Mixed,
    Hard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStashInfo {
    pub reference: String,
    pub commit_hash: String,
    pub parent_hash: String,
    pub date: String,
    pub subject: String,
    pub branch: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStashListResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stashes: Option<Vec<GitStashInfo>>,
}

impl GitStashListResult {
    pub fn success(stashes: Vec<GitStashInfo>) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            stashes: Some(stashes),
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
            stashes: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStashFileInfo {
    pub path: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStashFilesResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<GitStashFileInfo>>,
}

impl GitStashFilesResult {
    pub fn success(files: Vec<GitStashFileInfo>) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            files: Some(files),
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
            files: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStashContentResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document: Option<GitComparisonDocument>,
}

impl GitStashContentResult {
    pub fn success(document: GitComparisonDocument) -> Self {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeInfo {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub is_bare: bool,
    pub is_detached: bool,
    pub is_locked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_reason: Option<String>,
    pub is_prunable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prune_reason: Option<String>,
    pub is_current: bool,
    pub is_main: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeListResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktrees: Option<Vec<GitWorktreeInfo>>,
}

impl GitWorktreeListResult {
    pub fn success(worktrees: Vec<GitWorktreeInfo>) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            worktrees: Some(worktrees),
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
            worktrees: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeRemovalReadiness {
    pub can_remove: bool,
    pub is_clean: bool,
    pub has_active_terminal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeRemovalReadinessResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readiness: Option<GitWorktreeRemovalReadiness>,
}

impl GitWorktreeRemovalReadinessResult {
    pub fn success(readiness: GitWorktreeRemovalReadiness) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            readiness: Some(readiness),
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
            readiness: None,
        }
    }
}
