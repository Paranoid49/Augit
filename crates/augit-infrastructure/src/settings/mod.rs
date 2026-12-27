//! 设置与会话持久化。
//!
//! 存储路径为 `%LOCALAPPDATA%\Augit\settings.json`（或 `--settings-file` 指定的绝对文件）。
//! 读盘永不 panic，损坏或类型错误回退默认；写盘经同目录临时文件原子替换。

mod models;
mod store;

pub use models::{
    normalize_theme, ApplicationSettings, TerminalShellIds, ToolWindowLayoutSettings,
    WindowPlacementSettings, WorkspaceSettingsView, DEFAULT_UI_FONT_SIZE, FIXED_CODE_FONT_SIZE,
    FIXED_MONOSPACE_FONT_FAMILY, FIXED_TEXT_FONT_FAMILY, MAX_EXPANDED_DIRECTORIES, MAX_FONT_SIZE,
    MAX_OPEN_FILES, MAX_RECENT_WORKSPACES, MIN_FONT_SIZE,
};
pub use store::{default_settings_path, default_tool_window_layout, SessionUpdate, SettingsStore};
