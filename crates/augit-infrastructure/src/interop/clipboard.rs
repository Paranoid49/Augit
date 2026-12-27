//! 系统剪贴板的 Win32 Unicode 文本读写。

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

const CF_UNICODETEXT: u32 = 13;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardWriteResult {
    pub is_success: bool,
    pub error_message: Option<String>,
}

impl ClipboardWriteResult {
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

pub struct ClipboardText;

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

impl ClipboardText {
    /// 把文本以 `CF_UNICODETEXT`（UTF-16 + 结尾 NUL）写入系统剪贴板。
    pub fn try_set_text(text: &str) -> ClipboardWriteResult {
        if text.is_empty() {
            return ClipboardWriteResult::failure("没有可复制的文本。");
        }
        if unsafe { OpenClipboard(None) }.is_err() {
            return ClipboardWriteResult::failure("系统剪贴板当前被其他程序占用。");
        }
        let _guard = ClipboardGuard;
        if unsafe { EmptyClipboard() }.is_err() {
            return ClipboardWriteResult::failure("系统剪贴板当前不可用。");
        }

        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        let global = match unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) } {
            Ok(handle) => handle,
            Err(_) => return ClipboardWriteResult::failure("系统内存不足，无法复制。"),
        };

        let locked = unsafe { GlobalLock(global) };
        if locked.is_null() {
            unsafe {
                let _ = GlobalFree(Some(global));
            }
            return ClipboardWriteResult::failure("系统剪贴板当前不可用。");
        }
        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), locked as *mut u16, wide.len());
            // 最后一次解锁返回 false 且 last-error 为 NO_ERROR 属正常行为。
            let _ = GlobalUnlock(global);
        }

        let handle = HANDLE(global.0);
        if unsafe { SetClipboardData(CF_UNICODETEXT, Some(handle)) }.is_err() {
            unsafe {
                let _ = GlobalFree(Some(global));
            }
            return ClipboardWriteResult::failure("系统剪贴板当前不可用。");
        }
        // 所有权已转移给系统剪贴板；此处不得再释放 global。
        ClipboardWriteResult::success()
    }

    /// 读取系统剪贴板中的 Unicode 文本；没有文本或被占用时返回 `None`。
    pub fn try_get_text() -> Option<String> {
        if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_err() {
            return None;
        }
        if unsafe { OpenClipboard(None) }.is_err() {
            return None;
        }
        let _guard = ClipboardGuard;
        let handle = unsafe { GetClipboardData(CF_UNICODETEXT) }.ok()?;
        let global = HGLOBAL(handle.0);
        let source = unsafe { GlobalLock(global) };
        if source.is_null() {
            return None;
        }
        let mut length = 0usize;
        unsafe {
            let pointer = source as *const u16;
            // 有界扫描，避免异常共享内存缺少结尾 NUL 时越界。
            const MAXIMUM_TEXT_UNITS: usize = 64 * 1024 * 1024;
            while length < MAXIMUM_TEXT_UNITS && *pointer.add(length) != 0 {
                length += 1;
            }
            let slice = std::slice::from_raw_parts(pointer, length);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(global);
            Some(text)
        }
    }
}

pub fn try_set_text(text: &str) -> ClipboardWriteResult {
    ClipboardText::try_set_text(text)
}

pub fn try_get_text() -> Option<String> {
    ClipboardText::try_get_text()
}
