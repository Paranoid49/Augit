//! 按工作区路径命名的单实例窗口登记（共享内存保存首个窗口 HWND）。
//!
//! 窗口标题在 WebView2 下不可靠；后续实例直接用登记句柄恢复并激活已有窗口。

use std::path::Path;

use sha2::{Digest, Sha256};

use crate::files::path_util;

/// 同一工作区登记项的名字：`Augit.Shell.` + 小写完整路径 SHA-256 前 16 字节的大写十六进制。
pub fn registry_name(workspace_root: &Path) -> String {
    let full =
        path_util::full_path(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let normalized = full.to_string_lossy().to_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let prefix = hex::encode_upper(&digest[..16]);
    format!("Augit.Shell.{prefix}")
}

/// 登记句柄的 RAII 守卫；必须与窗口同寿命，最后关闭后共享内存对象被系统回收。
#[cfg(windows)]
#[derive(Debug)]
pub struct WorkspaceRegistration {
    mapping: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
unsafe impl Send for WorkspaceRegistration {}
#[cfg(windows)]
unsafe impl Sync for WorkspaceRegistration {}

#[cfg(windows)]
impl Drop for WorkspaceRegistration {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.mapping);
        }
    }
}

#[cfg(not(windows))]
#[derive(Debug)]
pub struct WorkspaceRegistration;

/// 单实例窗口登记表。类型别名 `WorkspaceInstanceCoordinator` 可直接调用同名关联函数。
pub struct WorkspaceWindowRegistry;

#[cfg(windows)]
impl WorkspaceWindowRegistry {
    /// 把当前窗口句柄登记到工作区共享内存，后续同工作区实例据此激活窗口。
    pub fn register(window: isize, workspace_root: &Path) -> Option<WorkspaceRegistration> {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows::Win32::System::Memory::{
            CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE,
            MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
        };

        if workspace_root.as_os_str().is_empty() {
            return None;
        }
        let name = registry_name(workspace_root);
        let wide_name: Vec<u16> = std::ffi::OsStr::new(&name)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mapping = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                std::mem::size_of::<i64>() as u32,
                PCWSTR(wide_name.as_ptr()),
            )
        }
        .ok()?;
        let view = unsafe {
            MapViewOfFile(
                mapping,
                FILE_MAP_READ | FILE_MAP_WRITE,
                0,
                0,
                std::mem::size_of::<i64>(),
            )
        };
        if view.Value.is_null() {
            unsafe {
                let _ = CloseHandle(mapping);
            }
            return None;
        }
        unsafe {
            std::ptr::write_unaligned(view.Value as *mut i64, window as i64);
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.Value });
        }
        Some(WorkspaceRegistration { mapping })
    }

    /// 若登记的句柄仍是可见有效窗口，则恢复并激活它，返回 `true`。
    /// 进程崩溃留下的陈旧/零句柄返回 `false`，由新实例正常启动并接管登记。
    pub fn try_activate(workspace_root: &Path) -> bool {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, HWND};
        use windows::Win32::System::Memory::{
            MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ,
            MEMORY_MAPPED_VIEW_ADDRESS,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            IsWindow, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
        };

        if workspace_root.as_os_str().is_empty() {
            return false;
        }
        let name = registry_name(workspace_root);
        let wide_name: Vec<u16> = std::ffi::OsStr::new(&name)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mapping =
            match unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(wide_name.as_ptr())) } {
                Ok(handle) => handle,
                Err(_) => return false,
            };
        let view =
            unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, std::mem::size_of::<i64>()) };
        if view.Value.is_null() {
            unsafe {
                let _ = CloseHandle(mapping);
            }
            return false;
        }
        let window = unsafe { std::ptr::read_unaligned(view.Value as *const i64) };
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.Value });
            let _ = CloseHandle(mapping);
        }
        if window == 0 {
            return false;
        }
        let raw = window as usize as *mut std::ffi::c_void;
        let handle = HWND(raw);
        unsafe {
            if !IsWindow(Some(handle)).as_bool() || !IsWindowVisible(handle).as_bool() {
                return false;
            }
            let _ = ShowWindow(handle, SW_RESTORE);
            let _ = SetForegroundWindow(handle);
        }
        true
    }
}

#[cfg(not(windows))]
impl WorkspaceWindowRegistry {
    pub fn register(_window: isize, _workspace_root: &Path) -> Option<WorkspaceRegistration> {
        None
    }

    pub fn try_activate(_workspace_root: &Path) -> bool {
        false
    }
}

/// 外壳兼容别名：提供 `register` / `try_activate` 的静态入口。
pub type WorkspaceInstanceCoordinator = WorkspaceWindowRegistry;

pub fn register(window: isize, workspace_root: &Path) -> Option<WorkspaceRegistration> {
    WorkspaceWindowRegistry::register(window, workspace_root)
}

pub fn try_activate(workspace_root: &Path) -> bool {
    WorkspaceWindowRegistry::try_activate(workspace_root)
}
