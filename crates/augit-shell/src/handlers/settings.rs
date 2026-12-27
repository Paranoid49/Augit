//! 设置、会话、字体清单与自动更新桥接处理器。

use std::sync::Mutex;

use serde_json::{json, Value};

use augit_infrastructure::settings::{
    normalize_theme, ApplicationSettings, SessionUpdate, TerminalShellIds, WorkspaceSettingsView,
    FIXED_CODE_FONT_SIZE, FIXED_MONOSPACE_FONT_FAMILY, FIXED_TEXT_FONT_FAMILY, MAX_FONT_SIZE,
    MIN_FONT_SIZE,
};

use crate::bridge::{
    param_bool, param_f64, param_string, param_string_list, BridgeError, BridgeHandler,
};
use crate::context::{CancelToken, ServiceContext};

pub struct SettingsHandler {
    context: ServiceContext,
    updates: Mutex<UpdateState>,
}

struct UpdateState {
    service: Option<augit_infrastructure::updates::UpdateService>,
    staged: Option<augit_infrastructure::updates::StagedUpdate>,
}

impl SettingsHandler {
    pub fn new(context: ServiceContext) -> Self {
        let service = if context.updates_enabled {
            augit_infrastructure::updates::UpdateService::new(current_version()).ok()
        } else {
            None
        };
        Self {
            context,
            updates: Mutex::new(UpdateState {
                service,
                staged: None,
            }),
        }
    }

    fn read_settings(&self) -> Result<Value, BridgeError> {
        let store = self.context.settings_store();
        let settings = store.load();
        let view = WorkspaceSettingsView::from_settings(&settings, &self.context.workspace_root);
        serde_json::to_value(view).map_err(|error| BridgeError::internal(error.to_string()))
    }

    fn write_settings(&self, params: &Value) -> Result<Value, BridgeError> {
        let store = self.context.settings_store();
        let workspace_text = self.context.workspace_root.to_string_lossy().into_owned();
        let updated = store
            .update(|current| merge_settings_update(current, params, &workspace_text))
            .map_err(map_store_error)?;
        Ok(json!({
            "saved": true,
            "theme": updated.theme,
            "fontSize": updated.ui_font_size(),
        }))
    }

    fn write_session(&self, params: &Value) -> Result<Value, BridgeError> {
        let store = self.context.settings_store();
        let update = SessionUpdate {
            open_files: param_string_list(params, "openFiles"),
            active_file: param_string(params, "activeFile"),
            expanded_directories: param_string_list(params, "expandedDirectories"),
        };
        store
            .write_session(&self.context.workspace_root, &update)
            .map_err(map_store_error)?;
        Ok(json!({ "saved": true }))
    }

    fn check_updates(&self, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let current_version = current_version();
        if !self.context.updates_enabled {
            return Ok(json!({
                "disabled": true,
                "available": false,
                "currentVersion": current_version,
            }));
        }
        let mut state = self
            .updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let service = state
            .service
            .as_mut()
            .ok_or_else(|| BridgeError::validation("自动更新服务未初始化。"))?;
        let result = service.check_with_cancel(|| cancel.is_cancelled());
        Ok(json!({
            "disabled": false,
            "available": result.available,
            "currentVersion": result.current_version,
            "version": result.version,
            "error": result.error,
        }))
    }

    fn download_update(&self, _cancel: &CancelToken) -> Result<Value, BridgeError> {
        if !self.context.updates_enabled {
            return Err(BridgeError::validation("当前实例未启用自动更新。"));
        }
        let mut state = self
            .updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let service = state
            .service
            .as_mut()
            .ok_or_else(|| BridgeError::validation("自动更新服务未初始化。"))?;
        let staged = service
            .download_last_with_cancel(|| _cancel.is_cancelled())
            .map_err(|error| BridgeError::validation(error.to_string()))?;
        let version = staged.manifest.version.clone();
        state.staged = Some(staged);
        Ok(json!({
            "downloaded": true,
            "version": version,
        }))
    }

    fn apply_update(&self) -> Result<Value, BridgeError> {
        if !self.context.updates_enabled {
            return Err(BridgeError::validation("当前实例未启用自动更新。"));
        }
        let state = self
            .updates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let staged = state
            .staged
            .as_ref()
            .ok_or_else(|| BridgeError::validation("没有已下载并校验的更新。"))?;
        let target = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
            .ok_or_else(|| BridgeError::validation("无法确定当前程序目录。"))?;
        if target.parent().is_none() || !target.join("Augit.exe").is_file() {
            return Err(BridgeError::validation(
                "当前程序目录不是可更新的便携版目录。",
            ));
        }
        let staged_executable = staged.app_directory.join("Augit.exe");
        if !staged_executable.is_file() {
            return Err(BridgeError::validation(
                "暂存更新缺少 Augit.exe，请重新下载。",
            ));
        }
        let started = std::process::Command::new(&staged_executable)
            .current_dir(&staged.app_directory)
            .arg("--apply-update")
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .arg("--target")
            .arg(&target)
            .spawn()
            .is_ok();
        if !started {
            return Err(BridgeError::validation("无法启动更新器。"));
        }
        Ok(json!({
            "started": true,
            "version": staged.manifest.version,
        }))
    }
}

fn current_version() -> String {
    option_env!("AUGIT_BUILD_VERSION")
        .unwrap_or(env!("CARGO_PKG_VERSION"))
        .split('+')
        .next()
        .unwrap_or(env!("CARGO_PKG_VERSION"))
        .to_owned()
}

impl BridgeHandler for SettingsHandler {
    fn handle(
        &self,
        method: &str,
        params: &Value,
        cancel: &CancelToken,
    ) -> Option<Result<Value, BridgeError>> {
        let result = match method {
            "settings/read" => self.read_settings(),
            "settings/fonts" => Ok(json!({ "families": crate::font_catalog::families() })),
            "settings/write" => self.write_settings(params),
            "session/write" => self.write_session(params),
            "update/check" => self.check_updates(cancel),
            "update/download" => self.download_update(cancel),
            "update/apply" => self.apply_update(),
            _ => return None,
        };
        Some(result)
    }
}

fn merge_settings_update(
    current: &ApplicationSettings,
    params: &Value,
    workspace_text: &str,
) -> ApplicationSettings {
    let mut updated = current.clone();

    if let Some(theme) = param_string(params, "theme")
        .as_deref()
        .and_then(normalize_theme)
    {
        updated.theme = theme.to_owned();
    }
    // 界面与等宽字体族由 2026-10-15 裁决固定，只允许调整界面字号。
    updated.text_font_family = FIXED_TEXT_FONT_FAMILY.to_owned();
    updated.monospace_font_family = FIXED_MONOSPACE_FONT_FAMILY.to_owned();
    updated.font_size = FIXED_CODE_FONT_SIZE;
    if let Some(size) = param_f64(params, "fontSize")
        .filter(|size| size.is_finite() && (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(size))
    {
        updated.text_font_size = Some(size);
    }
    if let Some(path) = param_string(params, "gitExecutablePath") {
        updated.git_executable_path = Some(path);
    }
    if let Some(shell) =
        param_string(params, "terminalShell").filter(|shell| TerminalShellIds::is_registered(shell))
    {
        updated.terminal_shell = shell;
    }
    if let Some(command) = param_string(params, "terminalCustomCommand") {
        updated.terminal_custom_command = Some(command);
    }
    if let Some(show) = param_bool(params, "showGitBranchesTags") {
        updated.show_git_branches_tags = show;
    }
    if let Some(group) = param_bool(params, "groupBranchesByDirectory") {
        updated.group_branches_by_directory = group;
    }
    if let Some(hide) = param_bool(params, "hideLargeFileWarning") {
        updated.hide_large_file_warning = hide;
    }

    let panel_width = param_f64(params, "projectPanelWidth")
        .filter(|size| size.is_finite() && (240.0..=1600.0).contains(size));
    let panel_height = param_f64(params, "bottomPanelHeight")
        .filter(|size| size.is_finite() && (180.0..=1200.0).contains(size));
    let writes_layout = panel_width.is_some() || panel_height.is_some();
    let layout_owner = current
        .tool_windows
        .workspace_root
        .clone()
        .or_else(|| current.last_workspace.clone());
    if writes_layout
        && layout_owner
            .as_deref()
            .is_some_and(|owner| !owner.eq_ignore_ascii_case(workspace_text))
    {
        // 新工作区第一次只拖一个面板时，不接管另一个工作区未提交的尺寸。
        updated.tool_windows = Default::default();
    }
    if let Some(width) = panel_width {
        updated.tool_windows.project_panel_width = Some(width);
    }
    if let Some(height) = panel_height {
        updated.tool_windows.bottom_panel_height = Some(height);
    }
    if writes_layout {
        updated.tool_windows.workspace_root = Some(workspace_text.to_owned());
    }
    updated
}

fn map_store_error(error: std::io::Error) -> BridgeError {
    BridgeError::validation(format!(
        "无法访问文件或目录，请检查权限或占用情况。（{}）",
        error.kind()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn context_with(file: PathBuf, workspace: &std::path::Path) -> ServiceContext {
        ServiceContext {
            workspace_root: workspace.to_path_buf(),
            settings_file: Some(file),
            events: std::sync::Arc::new(|_, _| {}),
            updates_enabled: false,
            refresh_trace_enabled: false,
            web_root: workspace.to_path_buf(),
        }
    }

    #[test]
    fn read_roundtrips_same_workspace_session() {
        let dir = tempdir().unwrap();
        let workspace = dir.path().join("repo");
        std::fs::create_dir_all(&workspace).unwrap();
        let file = dir.path().join("settings.json");
        let handler = SettingsHandler::new(context_with(file, &workspace));
        let read = handler
            .handle("settings/read", &json!({}), &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(read["fontSize"], 12.0);
        assert_eq!(read["codeFontSize"], 13.0);
        assert_eq!(read["theme"], "System");

        let saved = handler
            .handle(
                "settings/write",
                &json!({"theme": "dark", "fontSize": 15, "github": "ignored"}),
                &CancelToken::new(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(saved["theme"], "Dark");
        assert_eq!(saved["fontSize"], 15.0);

        handler
            .handle(
                "session/write",
                &json!({
                    "openFiles": ["src/main.rs"],
                    "activeFile": "src/main.rs",
                    "expandedDirectories": ["src"],
                }),
                &CancelToken::new(),
            )
            .unwrap()
            .unwrap();
        let read = handler
            .handle("settings/read", &json!({}), &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(read["openFiles"], json!(["src/main.rs"]));
        assert_eq!(read["expandedDirectories"], json!(["src"]));
    }

    #[test]
    fn invalid_enums_and_sizes_preserve_existing_values() {
        let dir = tempdir().unwrap();
        let workspace = dir.path().join("repo");
        std::fs::create_dir_all(&workspace).unwrap();
        let handler =
            SettingsHandler::new(context_with(dir.path().join("settings.json"), &workspace));
        handler
            .handle(
                "settings/write",
                &json!({"theme": "Purple", "fontSize": 99, "terminalShell": "Hack"}),
                &CancelToken::new(),
            )
            .unwrap()
            .unwrap();
        let read = handler
            .handle("settings/read", &json!({}), &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(read["theme"], "System");
        assert_eq!(read["fontSize"], 12.0);
        assert_eq!(read["terminalShell"], "WindowsPowerShell");
    }
}
