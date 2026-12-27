//! Git 运行环境检测结果。

use serde::{Deserialize, Serialize};

use super::version::GitVersion;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitRuntimeStatus {
    Available,
    NotFound,
    InvalidConfiguredPath,
    CannotStart,
    UnknownVersion,
    VersionTooOld,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRuntimeInfo {
    pub status: GitRuntimeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<GitVersion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
}

impl GitRuntimeInfo {
    pub fn is_available(&self) -> bool {
        self.status == GitRuntimeStatus::Available
    }

    pub fn available(executable_path: impl Into<String>, version: GitVersion) -> Self {
        Self {
            status: GitRuntimeStatus::Available,
            executable_path: Some(executable_path.into()),
            version: Some(version),
            unavailable_reason: None,
        }
    }

    pub fn unavailable(
        status: GitRuntimeStatus,
        unavailable_reason: impl Into<String>,
        executable_path: Option<String>,
        version: Option<GitVersion>,
    ) -> Self {
        debug_assert_ne!(status, GitRuntimeStatus::Available);
        Self {
            status,
            executable_path,
            version,
            unavailable_reason: Some(unavailable_reason.into()),
        }
    }

    /// 仅当运行环境可用且可执行文件路径非空时返回路径。
    pub fn executable(&self) -> Option<&str> {
        if self.is_available() {
            self.executable_path
                .as_deref()
                .filter(|path| !path.trim().is_empty())
        } else {
            None
        }
    }
}
