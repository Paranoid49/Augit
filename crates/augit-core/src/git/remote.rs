//! Remote 配置、拉取推送模式与 Push 预览模型。

use serde::{Deserialize, Serialize};

use super::repository::GitOperationFailureKind;
use super::status::GitStatusSnapshot;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRemoteInfo {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitPullMode {
    RepositoryConfigured,
    Merge,
    Rebase,
    FastForwardOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRemoteListResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remotes: Option<Vec<GitRemoteInfo>>,
}

impl GitRemoteListResult {
    pub fn success(remotes: Vec<GitRemoteInfo>) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            remotes: Some(remotes),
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
            remotes: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRemoteOperationResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_remotes: Option<Vec<GitRemoteInfo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_status: Option<GitStatusSnapshot>,
}

impl GitRemoteOperationResult {
    pub fn success(
        actual_remotes: Option<Vec<GitRemoteInfo>>,
        actual_status: Option<GitStatusSnapshot>,
    ) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            actual_remotes,
            actual_status,
        }
    }

    pub fn failure(
        failure_kind: GitOperationFailureKind,
        error_message: impl Into<String>,
        actual_remotes: Option<Vec<GitRemoteInfo>>,
        actual_status: Option<GitStatusSnapshot>,
    ) -> Self {
        debug_assert_ne!(failure_kind, GitOperationFailureKind::None);
        Self {
            is_success: false,
            failure_kind,
            error_message: Some(error_message.into()),
            actual_remotes,
            actual_status,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPushCommitPreview {
    pub hash: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPushPreview {
    pub local_reference: String,
    pub remote_name: String,
    pub remote_reference: String,
    pub commits: Vec<GitPushCommitPreview>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitPushPreviewResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<GitPushPreview>,
    pub can_define_remote: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_reference: Option<String>,
}

impl GitPushPreviewResult {
    pub fn success(preview: GitPushPreview) -> Self {
        let local_reference = Some(preview.local_reference.clone());
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            preview: Some(preview),
            can_define_remote: false,
            local_reference,
        }
    }

    pub fn failure(
        failure_kind: GitOperationFailureKind,
        error_message: impl Into<String>,
        can_define_remote: bool,
        local_reference: Option<String>,
    ) -> Self {
        debug_assert_ne!(failure_kind, GitOperationFailureKind::None);
        Self {
            is_success: false,
            failure_kind,
            error_message: Some(error_message.into()),
            preview: None,
            can_define_remote,
            local_reference,
        }
    }
}
