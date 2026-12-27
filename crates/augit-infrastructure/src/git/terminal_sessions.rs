//! Worktree 安全移除所用的内置终端会话租约。
//!
//! 锁文件目录、命名和哈希算法与 C# `TerminalSessionRegistry` 保持一致：
//! `%LOCALAPPDATA%\Augit\TerminalSessions\<SHA256(大写规范化路径)>.lock`，
//! 以 Windows 零共享方式打开；终端进程存在期间其他组件无法取得租约。

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn normalized_workspace_path(workspace_path: &str) -> Option<PathBuf> {
    let absolute = super::paths::absolute_pathbuf(workspace_path)?;
    Some(
        std::fs::canonicalize(&absolute)
            .map(strip_verbatim_prefix)
            .unwrap_or(absolute),
    )
}

#[cfg(windows)]
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

#[cfg(not(windows))]
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

#[derive(Debug, Clone)]
pub struct GitTerminalSessions {
    directory: PathBuf,
}

impl Default for GitTerminalSessions {
    fn default() -> Self {
        let base = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(env::temp_dir);
        Self {
            directory: base.join("Augit").join("TerminalSessions"),
        }
    }
}

impl GitTerminalSessions {
    pub fn new(directory: impl AsRef<Path>) -> Self {
        Self {
            directory: directory.as_ref().to_path_buf(),
        }
    }

    pub fn get_lock_path(&self, workspace_path: &str) -> Option<PathBuf> {
        // 解析 8.3 短名/符号链接别名后再哈希，确保 Git 返回的长路径与临时目录短路径取得同一把锁；
        // `canonicalize` 的 `\\?\` 前缀在哈希前去掉，保持与 C# 登记文件的命名兼容。
        let full = normalized_workspace_path(workspace_path)?;
        let text = full.to_string_lossy();
        let normalized = text.trim_end_matches(['/', '\\']).to_uppercase();
        let digest = Sha256::digest(normalized.as_bytes());
        Some(
            self.directory
                .join(format!("{}.lock", hex::encode_upper(digest))),
        )
    }

    /// 尝试登记当前进程对工作区的终端占用；失败返回 `None` 表示已有会话占用。
    pub fn try_acquire(&self, workspace_path: &str) -> Option<GitTerminalSessionLease> {
        let lock_path = self.get_lock_path(workspace_path)?;
        fs::create_dir_all(&self.directory).ok()?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_NONE: u32 = 0;
            const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
            options.share_mode(FILE_SHARE_NONE);
            options.custom_flags(FILE_FLAG_WRITE_THROUGH);
        }
        let mut file = options.open(&lock_path).ok()?;
        file.set_len(0).ok()?;
        let full = normalized_workspace_path(workspace_path)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| workspace_path.to_owned());
        writeln!(file, "{}\r", std::process::id()).ok()?;
        writeln!(file, "{}\r", full).ok()?;
        file.flush().ok()?;
        let _ = file.seek(SeekFrom::Start(0));
        Some(GitTerminalSessionLease {
            file: Some(file),
            lock_path,
        })
    }

    /// 是否存在运行中的内置终端占用。
    pub fn is_active(&self, workspace_path: &str) -> bool {
        self.try_acquire(workspace_path).is_none()
    }
}

#[derive(Debug)]
pub struct GitTerminalSessionLease {
    file: Option<File>,
    lock_path: PathBuf,
}

impl Drop for GitTerminalSessionLease {
    fn drop(&mut self) {
        // 先关闭文件释放共享锁，再移除锁文件；与 C# TerminalSessionLease 顺序一致。
        drop(self.file.take());
        let _ = fs::remove_file(&self.lock_path);
    }
}

#[cfg(test)]
mod tests {
    use super::GitTerminalSessions;

    #[test]
    fn git_terminal_lease_is_exclusive_and_reusable_after_drop() {
        let directory = tempfile::tempdir().unwrap();
        let sessions = GitTerminalSessions::new(directory.path());
        let workspace = directory.path().join("worktree");
        std::fs::create_dir_all(&workspace).unwrap();
        let workspace = workspace.to_string_lossy().into_owned();
        let lease = sessions.try_acquire(&workspace).expect("首次取得租约");
        assert!(sessions.try_acquire(&workspace).is_none());
        assert!(sessions.is_active(&workspace));
        drop(lease);
        assert!(!sessions.is_active(&workspace));
        assert!(sessions.try_acquire(&workspace).is_some());
    }
}
