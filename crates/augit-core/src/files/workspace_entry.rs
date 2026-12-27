//! 工作区目录项模型。

use serde::{Deserialize, Serialize};

/// 文件树中的单个目录项。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    /// 文件或目录名称。
    pub name: String,
    /// 本机完整路径。
    pub full_path: String,
    /// 是否为目录。
    pub is_directory: bool,
    /// 是否为符号链接、目录联接等重解析点。
    pub is_reparse_point: bool,
    /// 是否允许在文件树中展开（目录且不是重解析点）。
    pub can_expand: bool,
}

impl WorkspaceEntry {
    /// 创建目录项模型。
    pub fn new(
        name: impl Into<String>,
        full_path: impl Into<String>,
        is_directory: bool,
        is_reparse_point: bool,
        can_expand: bool,
    ) -> Self {
        Self {
            name: name.into(),
            full_path: full_path.into(),
            is_directory,
            is_reparse_point,
            can_expand,
        }
    }
}
