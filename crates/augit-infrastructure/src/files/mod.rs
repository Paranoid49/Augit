//! 工作区目录、安全路径与文件系统监听。

pub mod path_util;
pub mod safe_local_path;
pub mod workspace_directory;

pub use safe_local_path::{resolve_within_workspace, SafeLocalPathResolver};
pub use workspace_directory::{
    enumerate_children, validate_root, WorkspaceDirectoryService, WorkspaceValidationResult,
};
