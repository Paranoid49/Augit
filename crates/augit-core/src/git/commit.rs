//! 提交请求、仓库规则与提交结果模型。

use serde::{Deserialize, Serialize};

use super::repository::GitOperationFailureKind;
use super::status::GitStatusSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitCommitMessageSource {
    UserInput,
    GitGenerated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitRequest {
    pub selected_relative_paths: Vec<String>,
    pub message: String,
    #[serde(default)]
    pub amend: bool,
    #[serde(default)]
    pub message_source: GitCommitMessageSource,
}

impl Default for GitCommitMessageSource {
    fn default() -> Self {
        Self::UserInput
    }
}

impl GitCommitRequest {
    pub fn new(selected_relative_paths: Vec<String>, message: impl Into<String>) -> Self {
        Self {
            selected_relative_paths,
            message: message.into(),
            amend: false,
            message_source: GitCommitMessageSource::UserInput,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitPolicy {
    pub has_commit_message_hook: bool,
    pub has_commitlint_configuration: bool,
}

impl GitCommitPolicy {
    pub fn uses_repository_rules(&self) -> bool {
        self.has_commit_message_hook || self.has_commitlint_configuration
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitPolicyResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<GitCommitPolicy>,
}

impl GitCommitPolicyResult {
    pub fn success(policy: GitCommitPolicy) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            policy: Some(policy),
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
            policy: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitMessageResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl GitCommitMessageResult {
    pub fn success(message: impl Into<String>) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            message: Some(message.into()),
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
            message: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_status: Option<GitStatusSnapshot>,
}

impl GitCommitResult {
    pub fn success(commit_hash: impl Into<String>, actual_status: GitStatusSnapshot) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            commit_hash: Some(commit_hash.into()),
            actual_status: Some(actual_status),
        }
    }

    pub fn failure(
        failure_kind: GitOperationFailureKind,
        error_message: impl Into<String>,
        actual_status: Option<GitStatusSnapshot>,
    ) -> Self {
        debug_assert_ne!(failure_kind, GitOperationFailureKind::None);
        Self {
            is_success: false,
            failure_kind,
            error_message: Some(error_message.into()),
            commit_hash: None,
            actual_status,
        }
    }
}
