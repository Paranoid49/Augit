//! 高级 Git 操作（merge/rebase/cherry-pick/revert/smart checkout）会话模型。

use serde::{Deserialize, Serialize};

use super::repository::{GitOperationFailureKind, GitOperationKind};
use super::status::GitStatusSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitAdvancedOperationKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitOperationAction {
    Continue,
    Skip,
    Abort,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOperationRequest {
    pub kind: GitAdvancedOperationKind,
    pub revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitConflictFileInfo {
    pub relative_path: String,
    pub has_ancestor: bool,
    pub has_yours: bool,
    pub has_theirs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOperationSession {
    pub kind: GitOperationKind,
    pub is_in_progress: bool,
    pub has_conflicts: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_branch: Option<String>,
    pub conflict_files: Vec<GitConflictFileInfo>,
    pub can_continue: bool,
    pub can_skip: bool,
    pub can_abort: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_step: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_steps: Option<i32>,
    #[serde(default)]
    pub supports_continue: bool,
}

impl GitOperationSession {
    pub fn supports(&self, action: GitOperationAction) -> bool {
        match action {
            GitOperationAction::Continue => self.can_continue,
            GitOperationAction::Skip => self.can_skip,
            GitOperationAction::Abort => self.can_abort,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitAdvancedOperationResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<GitOperationSession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_status: Option<GitStatusSnapshot>,
}

impl GitAdvancedOperationResult {
    pub fn success(session: GitOperationSession, actual_status: Option<GitStatusSnapshot>) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            session: Some(session),
            actual_status,
        }
    }

    pub fn failure(
        failure_kind: GitOperationFailureKind,
        error_message: impl Into<String>,
        session: Option<GitOperationSession>,
        actual_status: Option<GitStatusSnapshot>,
    ) -> Self {
        debug_assert_ne!(failure_kind, GitOperationFailureKind::None);
        Self {
            is_success: false,
            failure_kind,
            error_message: Some(error_message.into()),
            session,
            actual_status,
        }
    }
}
