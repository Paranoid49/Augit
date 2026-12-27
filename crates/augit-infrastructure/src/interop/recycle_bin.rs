//! Windows 回收站操作（SHFileOperationW）。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::files::path_util;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecycleBinResult {
    pub is_success: bool,
    pub error_message: Option<String>,
}

impl RecycleBinResult {
    pub fn success() -> Self {
        Self {
            is_success: true,
            error_message: None,
        }
    }

    pub fn failure(message: impl Into<String>) -> Self {
        Self {
            is_success: false,
            error_message: Some(message.into()),
        }
    }
}

/// 将文件或目录移入 Windows 回收站（允许撤销、无确认框、无错误界面）。
pub fn move_to_recycle_bin(path: &Path) -> RecycleBinResult {
    let text = path.to_string_lossy();
    if text.trim().is_empty() {
        return RecycleBinResult::failure("待删除路径无效。");
    }
    let full = match path_util::full_path(path) {
        Ok(full) => full,
        Err(_) => return RecycleBinResult::failure("待删除路径无效。"),
    };
    if !full.is_file() && !full.is_dir() {
        return RecycleBinResult::failure("待删除文件已经不存在，请刷新后重试。");
    }
    recycle_full_path(&full)
}

/// 以 C# `WindowsRecycleBin.Move` 命名的别名。
pub fn move_path(path: &Path) -> RecycleBinResult {
    move_to_recycle_bin(path)
}

#[cfg(windows)]
fn recycle_full_path(full_path: &Path) -> RecycleBinResult {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{SHFileOperationW, FO_DELETE, SHFILEOPSTRUCTW};

    const ALLOW_UNDO: u16 = 0x0040;
    const NO_CONFIRMATION: u16 = 0x0010;
    const SILENT: u16 = 0x0004;
    const NO_ERROR_UI: u16 = 0x0400;

    let mut from: Vec<u16> = full_path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut operation = SHFILEOPSTRUCTW {
        hwnd: windows::Win32::Foundation::HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: ALLOW_UNDO | NO_CONFIRMATION | SILENT | NO_ERROR_UI,
        ..Default::default()
    };
    let result = unsafe { SHFileOperationW(&mut operation) };
    if result == 0 && !operation.fAnyOperationsAborted.as_bool() {
        return RecycleBinResult::success();
    }
    if operation.fAnyOperationsAborted.as_bool() {
        RecycleBinResult::failure("删除操作已取消，文件未进入回收站。")
    } else {
        RecycleBinResult::failure(format!("Windows 回收站操作失败，错误码 {result}。"))
    }
}

#[cfg(not(windows))]
fn recycle_full_path(_full_path: &Path) -> RecycleBinResult {
    RecycleBinResult::failure("Windows 回收站操作失败，错误码 -1。")
}

pub struct WindowsRecycleBin;

impl WindowsRecycleBin {
    pub fn move_to_recycle_bin(path: &Path) -> RecycleBinResult {
        move_to_recycle_bin(path)
    }

    pub fn move_path(path: &Path) -> RecycleBinResult {
        move_to_recycle_bin(path)
    }
}
