//! 基于独占文件句柄的终端会话锁。
//!
//! 锁必须由内核句柄持有：仅检查文件存在会留下进程崩溃后的永久假锁。

use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, SetEndOfFile, SetFilePointerEx, WriteFile,
    FILE_ATTRIBUTE_NORMAL, FILE_BEGIN, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_NONE, OPEN_ALWAYS,
};
use windows::Win32::System::Threading::GetCurrentProcessId;

use super::TerminalError;

#[derive(Debug)]
struct LockHandle(HANDLE);

// HANDLE 是内核对象引用，可跨线程移动；所有操作只通过只读句柄值完成。
unsafe impl Send for LockHandle {}
unsafe impl Sync for LockHandle {}

impl Drop for LockHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // 关闭独占句柄即释放锁。
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// 工作区终端会话注册表。
#[derive(Debug, Clone)]
pub struct TerminalSessionRegistry {
    directory: PathBuf,
}

impl TerminalSessionRegistry {
    /// 默认位置：`%LOCALAPPDATA%\Augit\TerminalSessions`。
    pub fn new() -> Result<Self, TerminalError> {
        let local = std::env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .filter(|value| !value.is_empty())
                    .map(|value| PathBuf::from(value).join("AppData").join("Local"))
            })
            .ok_or_else(|| TerminalError::Io("无法确定本地应用数据目录。".to_owned()))?;
        Ok(Self {
            directory: local.join("Augit").join("TerminalSessions"),
        })
    }

    /// 测试或隔离实例使用指定锁目录。
    pub fn with_directory(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// 对工作区取路径规范化后 SHA-256 的锁文件名；路径不需要预先存在。
    pub fn lock_path(&self, workspace_path: &Path) -> Result<PathBuf, TerminalError> {
        let raw = workspace_path.to_string_lossy();
        if raw.trim().is_empty() || raw.contains('\0') {
            return Err(TerminalError::InvalidArgument(
                "工作区路径为空或格式无效。".to_owned(),
            ));
        }
        let absolute = std::path::absolute(workspace_path)
            .map_err(|error| TerminalError::Io(format!("无法规范化工作区路径：{error}")))?;
        let normalized = absolute
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_uppercase();
        let digest = Sha256::digest(normalized.as_bytes());
        Ok(self
            .directory
            .join(format!("{}.lock", hex::encode_upper(digest))))
    }

    /// 尝试独占锁定工作区；已有活动会话或文件系统拒绝时返回 `None`。
    pub fn try_acquire(&self, workspace_path: &Path) -> Option<TerminalSessionLease> {
        self.acquire(workspace_path).ok()
    }

    /// 与 `try_acquire` 相同，但保留失败原因供诊断。
    pub fn acquire(&self, workspace_path: &Path) -> Result<TerminalSessionLease, TerminalError> {
        let lock_path = self.lock_path(workspace_path)?;
        fs::create_dir_all(&self.directory)
            .map_err(|error| TerminalError::Io(format!("无法创建终端会话锁目录：{error}")))?;
        let absolute_workspace = std::path::absolute(workspace_path)
            .map_err(|error| TerminalError::Io(format!("无法规范化工作区路径：{error}")))?;
        let wide_lock: Vec<u16> = OsStr::new(&lock_path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR::from_raw(wide_lock.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_WRITE_THROUGH,
                None,
            )
        }
        .map(LockHandle)
        .map_err(|error| TerminalError::Windows {
            operation: "锁定终端会话文件".to_owned(),
            code: error.code().0 as u32,
        })?;

        let content = format!(
            "{}\r\n{}\r\n",
            unsafe { GetCurrentProcessId() },
            absolute_workspace.to_string_lossy()
        );
        let write_result = (|| -> Result<(), TerminalError> {
            unsafe {
                SetFilePointerEx(handle.0, 0, None, FILE_BEGIN).map_err(|error| {
                    TerminalError::Windows {
                        operation: "定位终端会话文件".to_owned(),
                        code: error.code().0 as u32,
                    }
                })?;
                SetEndOfFile(handle.0).map_err(|error| TerminalError::Windows {
                    operation: "截断终端会话文件".to_owned(),
                    code: error.code().0 as u32,
                })?;
                WriteFile(handle.0, Some(content.as_bytes()), None, None).map_err(|error| {
                    TerminalError::Windows {
                        operation: "写入终端会话文件".to_owned(),
                        code: error.code().0 as u32,
                    }
                })?;
                FlushFileBuffers(handle.0).map_err(|error| TerminalError::Windows {
                    operation: "刷新终端会话文件".to_owned(),
                    code: error.code().0 as u32,
                })?;
            }
            Ok(())
        })();
        if let Err(error) = write_result {
            drop(handle);
            let _ = fs::remove_file(&lock_path);
            return Err(error);
        }

        Ok(TerminalSessionLease {
            handle: Some(handle),
            lock_path,
        })
    }

    /// 通过实际尝试加锁判断活动会话，不把陈旧文件误认成活动会话。
    pub fn is_active(&self, workspace_path: &Path) -> bool {
        self.try_acquire(workspace_path).is_none()
    }
}

/// 持有工作区独占锁；释放时先关闭句柄再清理锁文件。
#[derive(Debug)]
pub struct TerminalSessionLease {
    handle: Option<LockHandle>,
    lock_path: PathBuf,
}

impl TerminalSessionLease {
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }
}

impl Drop for TerminalSessionLease {
    fn drop(&mut self) {
        // 先关闭独占句柄，再删除文件；删除失败不覆盖调用方已有错误。
        drop(self.handle.take());
        let _ = fs::remove_file(&self.lock_path);
    }
}
