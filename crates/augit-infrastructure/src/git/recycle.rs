//! Windows 回收站封装（SHFileOperationW），供回滚删除本地新增/未跟踪文件使用。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::paths::normalize_full_path;

pub type RecycleMove = Arc<dyn Fn(&str) -> RecycleBinResult + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecycleBinResult {
    pub is_success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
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

/// 将路径移入回收站。测试和桥接可注入自定义实现以观察回收顺序或失败分支。
pub fn move_to_recycle_bin(path: &str) -> RecycleBinResult {
    let Some(full_path) = normalize_full_path(path) else {
        return RecycleBinResult::failure("待删除路径无效。");
    };
    if !std::path::Path::new(&full_path).exists() {
        return RecycleBinResult::failure("待删除文件已经不存在，请刷新后重试。");
    }
    #[cfg(windows)]
    {
        windows_recycle::move_to_recycle_bin(&full_path)
    }
    #[cfg(not(windows))]
    {
        let path = std::path::Path::new(&full_path);
        let result = if path.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
        match result {
            Ok(()) => RecycleBinResult::success(),
            Err(error) => RecycleBinResult::failure(format!("删除文件失败：{error}")),
        }
    }
}

#[cfg(windows)]
mod windows_recycle {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};

    use super::RecycleBinResult;

    const FILE_OPERATION_DELETE: u32 = 3;
    const ALLOW_UNDO: u16 = 0x0040;
    const NO_CONFIRMATION: u16 = 0x0010;
    const SILENT: u16 = 0x0004;
    const NO_ERROR_UI: u16 = 0x0400;

    #[repr(C)]
    struct ShFileOperationW {
        hwnd: *mut c_void,
        w_func: u32,
        p_from: *const u16,
        p_to: *mut u16,
        f_flags: u16,
        f_any_operations_aborted: i32,
        h_name_mappings: *mut c_void,
        lpsz_progress_title: *const u16,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(operation: *mut ShFileOperationW) -> i32;
    }

    pub fn move_to_recycle_bin(full_path: &str) -> RecycleBinResult {
        let mut from: Vec<u16> = OsStr::new(full_path).encode_wide().collect();
        for unit in &mut from {
            if *unit == 0 {
                return RecycleBinResult::failure("待删除路径无效。");
            }
        }
        from.push(0);
        from.push(0);
        let mut operation = ShFileOperationW {
            hwnd: null_mut(),
            w_func: FILE_OPERATION_DELETE,
            p_from: from.as_ptr(),
            p_to: null_mut(),
            f_flags: ALLOW_UNDO | NO_CONFIRMATION | SILENT | NO_ERROR_UI,
            f_any_operations_aborted: 0,
            h_name_mappings: null_mut(),
            lpsz_progress_title: null(),
        };
        let result = unsafe { SHFileOperationW(&mut operation) };
        if result == 0 && operation.f_any_operations_aborted == 0 {
            RecycleBinResult::success()
        } else if operation.f_any_operations_aborted != 0 {
            RecycleBinResult::failure("删除操作已取消，文件未进入回收站。")
        } else {
            RecycleBinResult::failure(format!("Windows 回收站操作失败，错误码 {result}。"))
        }
    }
}
