//! Windows 剪贴板、外部程序、回收站与单实例协调。
//!
//! 剪贴板与外部启动只封装最小 Win32 调用；回收站使用 `SHFileOperationW`；
//! 单实例通过按工作区路径命名的文件映射登记窗口句柄，不依赖窗口标题。

pub mod clipboard;
pub mod launcher;
pub mod recycle_bin;
pub mod workspace_registry;

pub use clipboard::{try_get_text, try_set_text, ClipboardText, ClipboardWriteResult};
pub use launcher::{
    create_augit_workspace_start_info, create_explorer_start_info, create_terminal_start_info,
    launch_spec, ExternalLaunchResult, ExternalProgramLauncher, LaunchSpec,
};
pub use recycle_bin::{move_path, move_to_recycle_bin, RecycleBinResult, WindowsRecycleBin};
pub use workspace_registry::{
    register, registry_name, try_activate, WorkspaceInstanceCoordinator, WorkspaceRegistration,
    WorkspaceWindowRegistry,
};
