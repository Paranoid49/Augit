//! 同一工作区的单实例窗口登记表。
//!
//! 与 C# 版共用命名约定：`Augit.Shell.<SHA256(小写全路径 UTF-8) 前 16 字节大写 HEX>` 的
//! 会话级文件映射，映射首 8 字节保存首个实例的窗口句柄。

use std::ffi::c_void;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::options::full_path;

/// 根据工作区全路径计算稳定的登记表名称。
pub fn registry_name(workspace_root: &Path) -> String {
    let full = full_path(workspace_root);
    let normalized = full.to_string_lossy().to_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let hex: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    format!("Augit.Shell.{hex}")
}

/// 已登记且仍然有效的窗口句柄容器。主窗口必须保持该值存活直到退出。
#[cfg(windows)]
pub struct WorkspaceRegistration {
    mapping: windows::Win32::Foundation::HANDLE,
    view: windows::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS,
}

#[cfg(windows)]
impl WorkspaceRegistration {
    /// 清除本实例登记的句柄，避免新实例错误激活尚未销毁的旧值。
    pub fn unregister(&self) {
        if !self.view.Value.is_null() {
            unsafe {
                std::ptr::write_volatile(self.view.Value.cast::<i64>(), 0);
            }
        }
    }
}

#[cfg(windows)]
impl Drop for WorkspaceRegistration {
    fn drop(&mut self) {
        self.unregister();
        unsafe {
            let _ = windows::Win32::System::Memory::UnmapViewOfFile(self.view);
            let _ = windows::Win32::Foundation::CloseHandle(self.mapping);
        }
    }
}

#[cfg(windows)]
fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 把本窗口句柄登记到该工作区的共享内存；失败返回 `None`，不阻止正常启动。
#[cfg(windows)]
pub fn register(window: isize, workspace_root: &Path) -> Option<WorkspaceRegistration> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::System::Memory::{
        CreateFileMappingW, MapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE,
    };

    let name = wide_null(&registry_name(workspace_root));
    unsafe {
        let mapping = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            None,
            PAGE_READWRITE,
            0,
            8,
            PCWSTR::from_raw(name.as_ptr()),
        )
        .ok()?;
        let view = MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, 8);
        if view.Value.is_null() {
            let _ = windows::Win32::Foundation::CloseHandle(mapping);
            return None;
        }
        std::ptr::write_volatile(view.Value.cast::<i64>(), window as i64);
        Some(WorkspaceRegistration { mapping, view })
    }
}

/// 登记表在当前线程环境中不可用时返回 `None`。
#[cfg(not(windows))]
pub fn register(_window: isize, _workspace_root: &Path) -> Option<WorkspaceRegistration> {
    None
}

/// 该工作区已有可见实例时激活其窗口并返回 `true`；陈旧句柄会被忽略。
#[cfg(windows)]
pub fn try_activate(workspace_root: &Path) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Memory::{
        MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindow, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    let name = wide_null(&registry_name(workspace_root));
    unsafe {
        let Ok(mapping) = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR::from_raw(name.as_ptr()))
        else {
            return false;
        };
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 8);
        if view.Value.is_null() {
            let _ = CloseHandle(mapping);
            return false;
        }
        let window = std::ptr::read_volatile(view.Value.cast::<i64>());
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(mapping);
        if window == 0 {
            return false;
        }
        let hwnd = HWND(window as usize as *mut c_void);
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
        true
    }
}

#[cfg(not(windows))]
pub fn try_activate(_workspace_root: &Path) -> bool {
    false
}

/// 清除指定工作区登记表中的窗口句柄（窗口销毁时调用，失败静默忽略）。
#[cfg(windows)]
pub fn clear(workspace_root: &Path) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Memory::{
        MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    };
    let name = wide_null(&registry_name(workspace_root));
    unsafe {
        if let Ok(mapping) = OpenFileMappingW(
            FILE_MAP_ALL_ACCESS.0,
            false,
            PCWSTR::from_raw(name.as_ptr()),
        ) {
            let view = MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, 8);
            if !view.Value.is_null() {
                std::ptr::write_volatile(view.Value.cast::<i64>(), 0);
                let _ = UnmapViewOfFile(view);
            }
            let _ = CloseHandle(mapping);
        }
    }
}

#[cfg(not(windows))]
pub fn clear(_workspace_root: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn registry_name_matches_csharp_sha256_convention() {
        assert_eq!(
            registry_name(&PathBuf::from(r"D:\repo\sample")),
            "Augit.Shell.076FA82BD6CFA5BAE49AC664287640E0"
        );
        assert_eq!(
            registry_name(&PathBuf::from(r"d:\REPO\SAMPLE")),
            "Augit.Shell.076FA82BD6CFA5BAE49AC664287640E0"
        );
        assert_eq!(
            registry_name(&PathBuf::from("D:\\repo\\说明")),
            "Augit.Shell.95A5F64E4D665FA743ECCABFBD984403"
        );
    }

    #[cfg(windows)]
    #[test]
    fn registration_round_trips_zero_handle_and_cleans_up() {
        let unique = std::env::temp_dir().join(format!(
            "augit-registry-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let guard = register(0, &unique).expect("创建文件映射");
        assert!(!try_activate(&unique));
        drop(guard);
        assert!(!try_activate(&unique));
    }
}
