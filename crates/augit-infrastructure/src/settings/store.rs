//! `%LOCALAPPDATA%\Augit\settings.json` 的原子读写与会话持久化。

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

use crate::files::path_util;
use crate::settings::models::{
    canonicalize_json_keys, has_appearance_version, ApplicationSettings, ToolWindowLayoutSettings,
    WindowPlacementSettings, WorkspaceSettingsView, MAX_RECENT_WORKSPACES,
};

static STORE_GATE: OnceLock<Mutex<()>> = OnceLock::new();

fn gate() -> &'static Mutex<()> {
    STORE_GATE.get_or_init(|| Mutex::new(()))
}

fn lock_gate() -> std::sync::MutexGuard<'static, ()> {
    gate()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 会话/标签写回的局部更新；空字段表示保留当前值。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionUpdate {
    pub open_files: Option<Vec<String>>,
    pub active_file: Option<String>,
    /// 工作区相对路径或绝对路径；持久化前还原为绝对路径并过滤到工作区范围内。
    pub expanded_directories: Option<Vec<String>>,
}

/// 设置和标签会话的磁盘存储。所有公共方法可在任意线程调用，写入按进程串行。
#[derive(Debug, Clone)]
pub struct SettingsStore {
    settings_path: PathBuf,
}

impl SettingsStore {
    /// `explicit_file` 对应审计参数 `--settings-file`（完全绝对路径；调用方解析校验）。
    /// 未提供时使用 `%LOCALAPPDATA%\Augit\settings.json`。
    pub fn new(explicit_file: Option<PathBuf>) -> Self {
        let settings_path = explicit_file.unwrap_or_else(default_settings_path);
        Self { settings_path }
    }

    pub fn settings_path(&self) -> &Path {
        &self.settings_path
    }

    /// 读取设置；缺失、损坏、类型错误等一律回退到已对齐的默认值，不 panic。
    pub fn load(&self) -> ApplicationSettings {
        let _guard = lock_gate();
        self.load_unlocked()
    }

    /// 规范化后以同目录临时文件加原子替换写盘。
    pub fn save(&self, settings: &ApplicationSettings) -> io::Result<()> {
        let _guard = lock_gate();
        self.save_unlocked(settings)
    }

    /// 进程内原子读改写；桥接设置写入和窗口关闭保存共用，避免整对象覆盖其他字段。
    pub fn update<F>(&self, update: F) -> io::Result<ApplicationSettings>
    where
        F: FnOnce(&ApplicationSettings) -> ApplicationSettings,
    {
        let _guard = lock_gate();
        let current = self.load_unlocked();
        let updated = update(&current).normalized();
        self.save_unlocked(&updated)?;
        Ok(updated)
    }

    /// 记录一次工作区打开：去重置顶、最多 10 个；切换工作区时清空旧会话并固定旧布局归属。
    pub fn remember_workspace(&self, root: &Path) -> io::Result<()> {
        let _guard = lock_gate();
        let full = path_util::full_path(root)?;
        let full_text = full.to_string_lossy().into_owned();
        let current = self.load_unlocked();

        let mut recent: Vec<String> = Vec::with_capacity(MAX_RECENT_WORKSPACES);
        recent.push(full_text.clone());
        for existing in &current.recent_workspaces {
            if path_util::eq_str_ignore_case(existing, &full_text) {
                continue;
            }
            recent.push(existing.clone());
            if recent.len() >= MAX_RECENT_WORKSPACES {
                break;
            }
        }
        let recent_changed = recent.len() != current.recent_workspaces.len()
            || recent
                .iter()
                .zip(current.recent_workspaces.iter())
                .any(|(left, right)| !path_util::eq_str_ignore_case(left, right));
        let last_changed = !current.last_workspace.as_deref().is_some_and(|last| {
            path_util::full_path(last)
                .map(|last| path_util::eq_ignore_case(&last, &full))
                .unwrap_or_else(|_| path_util::eq_str_ignore_case(last, &full_text))
        });
        if !recent_changed && !last_changed {
            return Ok(());
        }

        let mut updated = current.clone();
        updated.last_workspace = Some(full_text);
        updated.recent_workspaces = recent;
        if last_changed {
            // 会话只属于原 LastWorkspace；面板尺寸先固定给旧工作区。
            updated.tool_windows.workspace_root = updated
                .tool_windows
                .workspace_root
                .take()
                .or(current.last_workspace.clone());
            updated.open_files.clear();
            updated.active_file = None;
            updated.expanded_directories.clear();
        }
        self.save_unlocked(&updated)?;
        Ok(())
    }

    /// 写入标签会话、活动文件与展开目录；只允许保存当前工作区自己的会话数据。
    pub fn write_session(
        &self,
        workspace_root: &Path,
        update: &SessionUpdate,
    ) -> io::Result<ApplicationSettings> {
        let _guard = lock_gate();
        let workspace = path_util::full_path(workspace_root)?;
        let workspace_text = workspace.to_string_lossy().into_owned();
        let current = self.load_unlocked();
        let mut updated = current.clone();

        // 旧布局没有显式归属时，先固定给切换前的 LastWorkspace。
        updated.tool_windows.workspace_root = updated
            .tool_windows
            .workspace_root
            .take()
            .or(current.last_workspace.clone());

        let switching = current
            .last_workspace
            .as_deref()
            .map(|last| {
                path_util::full_path(last)
                    .map(|last| !path_util::eq_ignore_case(&last, &workspace))
                    .unwrap_or_else(|_| !path_util::eq_str_ignore_case(last, &workspace_text))
            })
            .unwrap_or(true);
        if switching {
            updated.open_files.clear();
            updated.active_file = None;
            updated.expanded_directories.clear();
        }
        updated.last_workspace = Some(workspace_text);

        if let Some(open_files) = &update.open_files {
            updated.open_files = open_files.clone();
        }
        if let Some(active_file) = &update.active_file {
            updated.active_file = Some(active_file.clone());
        }
        if let Some(directories) = &update.expanded_directories {
            let mut absolute = Vec::with_capacity(directories.len());
            for directory in directories {
                if directory.trim().is_empty() {
                    continue;
                }
                let combined = if Path::new(directory).is_absolute() {
                    PathBuf::from(directory)
                } else {
                    workspace.join(directory)
                };
                absolute.push(
                    path_util::full_path(combined)?
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            updated.expanded_directories = absolute;
        }

        let normalized = updated.normalized();
        self.save_unlocked(&normalized)?;
        Ok(normalized)
    }

    /// `write_session` 的别名，便于按 C# `WriteSession` 语义调用。
    pub fn save_session(
        &self,
        workspace_root: &Path,
        update: &SessionUpdate,
    ) -> io::Result<ApplicationSettings> {
        self.write_session(workspace_root, update)
    }

    /// 窗口关闭时仅更新摆放字段，保留其他设置与会话。
    pub fn update_window_placement(
        &self,
        window: WindowPlacementSettings,
    ) -> io::Result<ApplicationSettings> {
        self.update(|current| {
            let mut next = current.clone();
            next.window = window.clone();
            next
        })
    }

    /// 读取设置并按当前工作区门控生成桥接视图。
    pub fn read_settings(&self, workspace_root: &Path) -> WorkspaceSettingsView {
        self.view_for_workspace(&self.load(), workspace_root)
    }

    pub fn view_for_workspace(
        &self,
        settings: &ApplicationSettings,
        workspace_root: &Path,
    ) -> WorkspaceSettingsView {
        WorkspaceSettingsView::from_settings(settings, workspace_root)
    }

    fn load_unlocked(&self) -> ApplicationSettings {
        match self.try_load() {
            Ok(settings) => settings,
            Err(()) => ApplicationSettings::default().normalized(),
        }
    }

    fn try_load(&self) -> Result<ApplicationSettings, ()> {
        if !self.settings_path.exists() {
            return Ok(ApplicationSettings::default().normalized());
        }
        let json = fs::read_to_string(&self.settings_path).map_err(|_| ())?;
        let value: Value = serde_json::from_str(&json).map_err(|_| ())?;
        let root = value.as_object().ok_or(())?;
        let had_appearance_version = has_appearance_version(root);
        let canonical = canonicalize_json_keys(value);
        let mut settings: ApplicationSettings =
            serde_json::from_value(canonical).map_err(|_| ())?;
        if !had_appearance_version {
            settings.appearance_version = 0;
        }
        Ok(settings.align_appearance().normalized())
    }

    fn save_unlocked(&self, settings: &ApplicationSettings) -> io::Result<()> {
        let normalized = settings.normalized();
        let parent = self
            .settings_path
            .parent()
            .filter(|directory| !directory.as_os_str().is_empty())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "设置文件必须位于一个目录中。")
            })?;
        fs::create_dir_all(parent)?;
        let json = serde_json::to_vec_pretty(&normalized)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let temporary = temporary_path_for(&self.settings_path);
        let result = (|| -> io::Result<()> {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(&json)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            drop(file);
            atomic_replace(&temporary, &self.settings_path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

fn temporary_path_for(path: &Path) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

#[cfg(windows)]
fn atomic_replace(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let source_wide: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination_wide: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        MoveFileExW(
            PCWSTR(source_wide.as_ptr()),
            PCWSTR(destination_wide.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| {
        let code = error.code().0 as u32;
        let raw = if code & 0xFFFF_0000 == 0x8007_0000 {
            (code & 0xFFFF) as i32
        } else {
            code as i32
        };
        io::Error::from_raw_os_error(raw)
    })
}

#[cfg(not(windows))]
fn atomic_replace(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

/// `%LOCALAPPDATA%\Augit\settings.json`；环境变量缺失时回退用户目录，仍缺失时使用相对默认路径。
pub fn default_settings_path() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            return PathBuf::from(local).join("Augit").join("settings.json");
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        if !profile.is_empty() {
            return PathBuf::from(profile)
                .join("AppData")
                .join("Local")
                .join("Augit")
                .join("settings.json");
        }
    }
    PathBuf::from("Augit").join("settings.json")
}

/// 供桥接或窗口代码从布局配置复制时使用。
pub fn default_tool_window_layout() -> ToolWindowLayoutSettings {
    ToolWindowLayoutSettings::default()
}
