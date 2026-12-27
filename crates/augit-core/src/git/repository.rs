//! 仓库快照与操作结果模型。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitRepositoryKind {
    PlainDirectory,
    WorkingTree,
    BareRepository,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitOperationKind {
    None,
    Merge,
    Rebase,
    CherryPick,
    Revert,
    SmartCheckout,
    Bisect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRepositorySnapshot {
    pub kind: GitRepositoryKind,
    pub workspace_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_common_directory: Option<String>,
    pub operation: GitOperationKind,
    pub has_conflicts: bool,
}

impl GitRepositorySnapshot {
    pub fn is_repository(&self) -> bool {
        self.kind != GitRepositoryKind::PlainDirectory
    }

    pub fn plain_directory(workspace_path: impl Into<String>) -> Self {
        Self {
            kind: GitRepositoryKind::PlainDirectory,
            workspace_path: workspace_path.into(),
            repository_root: None,
            git_directory: None,
            git_common_directory: None,
            operation: GitOperationKind::None,
            has_conflicts: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitOperationFailureKind {
    None,
    Cancelled,
    TimedOut,
    InteractiveInputRequired,
    CommandFailed,
    InvalidRequest,
}

impl GitOperationFailureKind {
    /// 命令层没有失败类别时统一归为执行失败。
    pub fn normalized(self) -> Self {
        if self == Self::None {
            Self::CommandFailed
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRepositoryOperationResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<GitRepositorySnapshot>,
}

impl GitRepositoryOperationResult {
    pub fn is_cancelled(&self) -> bool {
        self.failure_kind == GitOperationFailureKind::Cancelled
    }

    pub fn success(repository: GitRepositorySnapshot) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            repository: Some(repository),
        }
    }

    pub fn failure(
        failure_kind: GitOperationFailureKind,
        error_message: impl Into<String>,
        repository: Option<GitRepositorySnapshot>,
    ) -> Self {
        debug_assert_ne!(failure_kind, GitOperationFailureKind::None);
        Self {
            is_success: false,
            failure_kind,
            error_message: Some(error_message.into()),
            repository,
        }
    }
}
