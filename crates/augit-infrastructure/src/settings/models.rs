//! 应用设置模型与桥接读取视图。

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::files::path_util;

/// 界面字号默认值（2026-10-15 外观基准）。
pub const DEFAULT_UI_FONT_SIZE: f64 = 12.0;
/// 只读正文、Diff 与终端的固定等宽字号。
pub const FIXED_CODE_FONT_SIZE: f64 = 13.0;
/// 固定界面字体族。
pub const FIXED_TEXT_FONT_FAMILY: &str = "Microsoft YaHei UI";
/// 固定等宽字体族。
pub const FIXED_MONOSPACE_FONT_FAMILY: &str = "JetBrains Mono";

pub const MIN_FONT_SIZE: f64 = 9.0;
pub const MAX_FONT_SIZE: f64 = 40.0;
pub const MAX_OPEN_FILES: usize = 50;
pub const MAX_EXPANDED_DIRECTORIES: usize = 50;
pub const MAX_RECENT_WORKSPACES: usize = 10;

/// 终端 Shell 的登记标识与归一化规则。
pub struct TerminalShellIds;

impl TerminalShellIds {
    pub const WINDOWS_POWERSHELL: &'static str = "WindowsPowerShell";
    pub const POWERSHELL7: &'static str = "PowerShell7";
    pub const COMMAND_PROMPT: &'static str = "CommandPrompt";
    pub const GIT_BASH: &'static str = "GitBash";
    pub const WSL: &'static str = "Wsl";
    pub const CUSTOM: &'static str = "Custom";

    /// 未知或缺失值统一回退到首次默认的 Windows PowerShell。
    pub fn normalize(shell: Option<&str>) -> &'static str {
        match shell {
            Some(Self::POWERSHELL7) => Self::POWERSHELL7,
            Some(Self::COMMAND_PROMPT) => Self::COMMAND_PROMPT,
            Some(Self::GIT_BASH) => Self::GIT_BASH,
            Some(Self::WSL) => Self::WSL,
            Some(Self::CUSTOM) => Self::CUSTOM,
            _ => Self::WINDOWS_POWERSHELL,
        }
    }

    pub fn is_registered(shell: &str) -> bool {
        matches!(
            shell,
            Self::WINDOWS_POWERSHELL
                | Self::POWERSHELL7
                | Self::COMMAND_PROMPT
                | Self::GIT_BASH
                | Self::WSL
                | Self::CUSTOM
        )
    }
}

/// 主题只接受 System、Light、Dark；大小写不敏感，返回规范拼写。
pub fn normalize_theme(theme: &str) -> Option<&'static str> {
    if theme.eq_ignore_ascii_case("system") {
        Some("System")
    } else if theme.eq_ignore_ascii_case("light") {
        Some("Light")
    } else if theme.eq_ignore_ascii_case("dark") {
        Some("Dark")
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowPlacementSettings {
    #[serde(default)]
    pub left: Option<f64>,
    #[serde(default)]
    pub top: Option<f64>,
    #[serde(default = "default_window_width")]
    pub width: f64,
    #[serde(default = "default_window_height")]
    pub height: f64,
    #[serde(default)]
    pub is_maximized: bool,
}

impl Default for WindowPlacementSettings {
    fn default() -> Self {
        Self {
            left: None,
            top: None,
            width: default_window_width(),
            height: default_window_height(),
            is_maximized: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolWindowLayoutSettings {
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub project_panel_width: Option<f64>,
    #[serde(default)]
    pub bottom_panel_height: Option<f64>,
}

impl Default for ToolWindowLayoutSettings {
    fn default() -> Self {
        Self {
            workspace_root: None,
            project_panel_width: None,
            bottom_panel_height: None,
        }
    }
}

fn default_appearance_version() -> i32 {
    1
}

fn default_version() -> i32 {
    1
}

fn default_theme() -> String {
    "System".to_owned()
}

fn default_text_font_family() -> String {
    FIXED_TEXT_FONT_FAMILY.to_owned()
}

fn default_monospace_font_family() -> String {
    FIXED_MONOSPACE_FONT_FAMILY.to_owned()
}

fn default_font_size() -> f64 {
    FIXED_CODE_FONT_SIZE
}

fn default_text_font_size() -> Option<f64> {
    Some(DEFAULT_UI_FONT_SIZE)
}

fn default_terminal_shell() -> String {
    TerminalShellIds::WINDOWS_POWERSHELL.to_owned()
}

fn default_true() -> bool {
    true
}

fn default_window_width() -> f64 {
    1180.0
}

fn default_window_height() -> f64 {
    760.0
}

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    let option = Option::<T>::deserialize(deserializer)?;
    Ok(option.unwrap_or_default())
}

/// 应用级持久化设置；JSON 使用 camelCase 字段名与前端及 C# 契约一致。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationSettings {
    #[serde(default = "default_appearance_version")]
    pub appearance_version: i32,
    #[serde(default = "default_version")]
    pub version: i32,
    #[serde(default)]
    pub last_workspace: Option<String>,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_text_font_family")]
    pub text_font_family: String,
    #[serde(default = "default_monospace_font_family")]
    pub monospace_font_family: String,
    #[serde(default = "default_font_size")]
    pub font_size: f64,
    #[serde(default = "default_text_font_size")]
    pub text_font_size: Option<f64>,
    #[serde(default)]
    pub git_executable_path: Option<String>,
    #[serde(default = "default_terminal_shell")]
    pub terminal_shell: String,
    #[serde(default)]
    pub terminal_custom_command: Option<String>,
    #[serde(default = "default_true")]
    pub show_git_branches_tags: bool,
    #[serde(default = "default_true")]
    pub group_branches_by_directory: bool,
    #[serde(default)]
    pub hide_large_file_warning: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub window: WindowPlacementSettings,
    #[serde(default, deserialize_with = "null_as_default")]
    pub tool_windows: ToolWindowLayoutSettings,
    #[serde(default)]
    pub open_files: Vec<String>,
    #[serde(default)]
    pub active_file: Option<String>,
    #[serde(default)]
    pub expanded_directories: Vec<String>,
    #[serde(default)]
    pub recent_workspaces: Vec<String>,
}

impl Default for ApplicationSettings {
    fn default() -> Self {
        Self {
            appearance_version: 1,
            version: 1,
            last_workspace: None,
            theme: "System".to_owned(),
            text_font_family: FIXED_TEXT_FONT_FAMILY.to_owned(),
            monospace_font_family: FIXED_MONOSPACE_FONT_FAMILY.to_owned(),
            font_size: FIXED_CODE_FONT_SIZE,
            text_font_size: Some(DEFAULT_UI_FONT_SIZE),
            git_executable_path: None,
            terminal_shell: TerminalShellIds::WINDOWS_POWERSHELL.to_owned(),
            terminal_custom_command: None,
            show_git_branches_tags: true,
            group_branches_by_directory: true,
            hide_large_file_warning: false,
            window: WindowPlacementSettings::default(),
            tool_windows: ToolWindowLayoutSettings::default(),
            open_files: Vec::new(),
            active_file: None,
            expanded_directories: Vec::new(),
            recent_workspaces: Vec::new(),
        }
    }
}

impl ApplicationSettings {
    /// 界面字号；缺失独立值时沿用旧共享字号（随后被固定等宽字号归一化）。
    pub fn ui_font_size(&self) -> f64 {
        self.text_font_size.unwrap_or(self.font_size)
    }

    /// 旧外观只迁移一次；正文与界面字体族固定，其他会话数据保持不动。
    pub fn align_appearance(&self) -> Self {
        let mut aligned = self.clone();
        if aligned.appearance_version < 1 {
            aligned.appearance_version = 1;
            aligned.theme = "Light".to_owned();
            aligned.text_font_family = FIXED_TEXT_FONT_FAMILY.to_owned();
            aligned.text_font_size = Some(DEFAULT_UI_FONT_SIZE);
        }
        aligned.text_font_family = FIXED_TEXT_FONT_FAMILY.to_owned();
        aligned.monospace_font_family = FIXED_MONOSPACE_FONT_FAMILY.to_owned();
        aligned.font_size = FIXED_CODE_FONT_SIZE;
        aligned
    }

    /// 写入前及损坏字段读取后的归一化；保持与 `SettingsStore::save` 一致。
    pub fn normalized(&self) -> Self {
        let mut settings = self.align_appearance();
        settings.theme = normalize_theme(&settings.theme)
            .unwrap_or("System")
            .to_owned();
        settings.terminal_shell =
            TerminalShellIds::normalize(Some(&settings.terminal_shell)).to_owned();
        settings.terminal_custom_command = settings
            .terminal_custom_command
            .take()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        settings.font_size = FIXED_CODE_FONT_SIZE;
        if let Some(size) = settings.text_font_size {
            settings.text_font_size = Some(if size.is_finite() {
                size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
            } else {
                DEFAULT_UI_FONT_SIZE
            });
        }

        let mut seen_files: Vec<String> = Vec::new();
        let open_files: Vec<String> = settings
            .open_files
            .iter()
            .filter(|path| !path.trim().is_empty())
            .filter(|path| {
                if seen_files
                    .iter()
                    .any(|existing| path_util::eq_str_ignore_case(existing, path))
                {
                    false
                } else {
                    seen_files.push((*path).clone());
                    true
                }
            })
            .take(MAX_OPEN_FILES)
            .cloned()
            .collect();
        let active_file = settings.active_file.as_ref().and_then(|active| {
            open_files
                .iter()
                .find(|path| path_util::eq_str_ignore_case(path, active))
                .cloned()
        });
        settings.open_files = open_files;
        settings.active_file = active_file;

        settings.expanded_directories = match settings.last_workspace.as_deref() {
            Some(root) if !root.trim().is_empty() => {
                let root_full = path_util::full_path(root).ok();
                match root_full {
                    Some(root_full) => {
                        let mut seen: Vec<String> = Vec::new();
                        let mut values: Vec<String> = Vec::new();
                        for directory in &settings.expanded_directories {
                            if directory.trim().is_empty() {
                                continue;
                            }
                            let Ok(full) = path_util::full_path(directory) else {
                                continue;
                            };
                            if !path_util::is_within_path(&root_full, &full) {
                                continue;
                            }
                            let text = full.to_string_lossy().into_owned();
                            if seen
                                .iter()
                                .any(|existing| path_util::eq_str_ignore_case(existing, &text))
                            {
                                continue;
                            }
                            seen.push(text.clone());
                            values.push(text);
                            if values.len() >= MAX_EXPANDED_DIRECTORIES {
                                break;
                            }
                        }
                        values
                    }
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        };

        let mut seen_recent: Vec<String> = Vec::new();
        let mut recent: Vec<String> = Vec::new();
        for path in &settings.recent_workspaces {
            if path.trim().is_empty() {
                continue;
            }
            let Ok(full) = path_util::full_path(path) else {
                continue;
            };
            let text = full.to_string_lossy().into_owned();
            if seen_recent
                .iter()
                .any(|existing| path_util::eq_str_ignore_case(existing, &text))
            {
                continue;
            }
            seen_recent.push(text.clone());
            recent.push(text);
            if recent.len() >= MAX_RECENT_WORKSPACES {
                break;
            }
        }
        settings.recent_workspaces = recent;

        settings.window = WindowPlacementSettings {
            left: settings.window.left.filter(|value| value.is_finite()),
            top: settings.window.top.filter(|value| value.is_finite()),
            width: settings
                .window
                .width
                .is_finite()
                .then(|| settings.window.width.clamp(320.0, 20_000.0))
                .unwrap_or(1180.0),
            height: settings
                .window
                .height
                .is_finite()
                .then(|| settings.window.height.clamp(320.0, 20_000.0))
                .unwrap_or(760.0),
            is_maximized: settings.window.is_maximized,
        };

        let layout_owner = settings
            .tool_windows
            .workspace_root
            .as_deref()
            .filter(|owner| !owner.is_empty())
            .and_then(|owner| path_util::full_path(owner).ok())
            .map(|owner| owner.to_string_lossy().into_owned());
        settings.tool_windows = ToolWindowLayoutSettings {
            workspace_root: layout_owner,
            project_panel_width: normalize_dimension(
                settings.tool_windows.project_panel_width,
                240.0,
                1600.0,
            ),
            bottom_panel_height: normalize_dimension(
                settings.tool_windows.bottom_panel_height,
                180.0,
                1200.0,
            ),
        };

        settings
    }
}

fn normalize_dimension(value: Option<f64>, minimum: f64, maximum: f64) -> Option<f64> {
    value.and_then(|number| number.is_finite().then(|| number.clamp(minimum, maximum)))
}

/// `settings/read` 返回给前端的结构；字段名、可选字段省缺与 C# 契约一致。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSettingsView {
    pub theme: String,
    pub text_font_family: String,
    pub monospace_font_family: String,
    /// 界面字号；桥接契约中的 `fontSize`。
    pub font_size: f64,
    /// 固定等宽正文/终端字号 13。
    pub code_font_size: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_executable_path: Option<String>,
    pub terminal_shell: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_custom_command: Option<String>,
    pub show_git_branches_tags: bool,
    pub group_branches_by_directory: bool,
    pub hide_large_file_warning: bool,
    pub recent_workspaces: Vec<String>,
    pub open_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_file: Option<String>,
    pub expanded_directories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_panel_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_panel_height: Option<f64>,
}

impl WorkspaceSettingsView {
    /// 只在会话/布局归属于当前工作区时下发对应数据，并把展开目录还原成相对路径。
    pub fn from_settings(settings: &ApplicationSettings, workspace_root: &std::path::Path) -> Self {
        let workspace =
            path_util::full_path(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
        let same_workspace = settings
            .last_workspace
            .as_deref()
            .and_then(|last| path_util::full_path(last).ok())
            .is_some_and(|last| path_util::eq_ignore_case(&last, &workspace));
        let layout_owner = settings
            .tool_windows
            .workspace_root
            .as_deref()
            .or(settings.last_workspace.as_deref());
        let same_layout_workspace = layout_owner
            .and_then(|owner| path_util::full_path(owner).ok())
            .is_some_and(|owner| path_util::eq_ignore_case(&owner, &workspace));

        let expanded_directories = if same_workspace {
            settings
                .expanded_directories
                .iter()
                .filter_map(|directory| relative_directory(&workspace, directory))
                .collect()
        } else {
            Vec::new()
        };

        Self {
            theme: settings.theme.clone(),
            text_font_family: settings.text_font_family.clone(),
            monospace_font_family: settings.monospace_font_family.clone(),
            font_size: settings.ui_font_size(),
            code_font_size: settings.font_size,
            git_executable_path: settings.git_executable_path.clone(),
            terminal_shell: settings.terminal_shell.clone(),
            terminal_custom_command: settings.terminal_custom_command.clone(),
            show_git_branches_tags: settings.show_git_branches_tags,
            group_branches_by_directory: settings.group_branches_by_directory,
            hide_large_file_warning: settings.hide_large_file_warning,
            recent_workspaces: settings.recent_workspaces.clone(),
            open_files: if same_workspace {
                settings.open_files.clone()
            } else {
                Vec::new()
            },
            active_file: if same_workspace {
                settings.active_file.clone()
            } else {
                None
            },
            expanded_directories,
            project_panel_width: if same_layout_workspace {
                settings.tool_windows.project_panel_width
            } else {
                None
            },
            bottom_panel_height: if same_layout_workspace {
                settings.tool_windows.bottom_panel_height
            } else {
                None
            },
        }
    }
}

fn relative_directory(workspace_root: &std::path::Path, directory: &str) -> Option<String> {
    let directory = path_util::full_path(directory).ok()?;
    let parts = path_util::strip_prefix_ignore_case(workspace_root, &directory)?;
    if parts.is_empty()
        || parts
            .iter()
            .any(|component| component == ".." || component == ".")
    {
        return None;
    }
    Some(parts.join("/"))
}

/// 将大小写不同的历史字段名映射到当前 camelCase 键名。
pub(crate) fn canonicalize_json_keys(value: Value) -> Value {
    const KNOWN_KEYS: &[(&str, &str)] = &[
        ("appearanceversion", "appearanceVersion"),
        ("version", "version"),
        ("lastworkspace", "lastWorkspace"),
        ("theme", "theme"),
        ("textfontfamily", "textFontFamily"),
        ("monospacefontfamily", "monospaceFontFamily"),
        ("fontsize", "fontSize"),
        ("textfontsize", "textFontSize"),
        ("gitexecutablepath", "gitExecutablePath"),
        ("terminalshell", "terminalShell"),
        ("terminalcustomcommand", "terminalCustomCommand"),
        ("showgitbranchestags", "showGitBranchesTags"),
        ("groupbranchesbydirectory", "groupBranchesByDirectory"),
        ("hidelargefilewarning", "hideLargeFileWarning"),
        ("window", "window"),
        ("toolwindows", "toolWindows"),
        ("openfiles", "openFiles"),
        ("activefile", "activeFile"),
        ("expandeddirectories", "expandedDirectories"),
        ("recentworkspaces", "recentWorkspaces"),
        ("left", "left"),
        ("top", "top"),
        ("width", "width"),
        ("height", "height"),
        ("ismaximized", "isMaximized"),
        ("workspaceroot", "workspaceRoot"),
        ("projectpanelwidth", "projectPanelWidth"),
        ("bottompanelheight", "bottomPanelHeight"),
    ];
    match value {
        Value::Object(map) => {
            let mut canonical = serde_json::Map::new();
            for (key, value) in map {
                let lower = key.to_ascii_lowercase();
                let mapped = KNOWN_KEYS
                    .iter()
                    .find(|(known, _)| *known == lower)
                    .map(|(_, canonical)| (*canonical).to_owned())
                    .unwrap_or(key);
                canonical.insert(mapped, canonicalize_json_keys(value));
            }
            Value::Object(canonical)
        }
        Value::Array(items) => {
            Value::Array(items.into_iter().map(canonicalize_json_keys).collect())
        }
        other => other,
    }
}

pub(crate) fn has_appearance_version(root: &serde_json::Map<String, Value>) -> bool {
    root.keys()
        .any(|key| key.eq_ignore_ascii_case("appearanceVersion"))
}
