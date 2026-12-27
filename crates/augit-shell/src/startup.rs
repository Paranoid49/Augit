//! 启动期的设置、主题与工作区解析。
//!
//! 命令行显式工作区永远优先；未指定时才恢复设置里仍然可用的最近目录，否则保持当前目录。

use std::path::{Path, PathBuf};

use augit_infrastructure::files::WorkspaceDirectoryService;
use augit_infrastructure::settings::{ApplicationSettings, SettingsStore};

use crate::options::{full_path, local_app_data_dir, ShellOptions};
use crate::theme::resolve_effective_theme;

/// 读取设置；基础设施存储已将缺失/损坏/无权限统一回退默认值，因此启动不会因设置失败。
pub fn load_settings(settings_file: Option<&Path>) -> ApplicationSettings {
    SettingsStore::new(settings_file.map(Path::to_path_buf)).load()
}

/// 无显式 `--theme` 时按设置解析；`System` 跟随系统。保留原始模式用于系统主题广播判断。
pub fn resolve_theme(
    options: &mut ShellOptions,
    settings: &ApplicationSettings,
    system_is_dark: Option<bool>,
) -> String {
    let mode = options
        .theme
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| settings.theme.clone());
    let effective =
        resolve_effective_theme(options.theme.as_deref(), &settings.theme, system_is_dark);
    options.theme = Some(effective.clone());
    options.theme_mode = mode.clone();
    mode
}

/// 未显式指定工作区时恢复设置里的最近目录；路径必须仍通过固定本地目录校验。
pub fn resolve_workspace(options: &ShellOptions, settings: &ApplicationSettings) -> ShellOptions {
    if options.workspace_explicit {
        return options.clone();
    }
    let Some(last) = settings
        .last_workspace
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    else {
        return options.clone();
    };
    let validation = WorkspaceDirectoryService::validate_root(last);
    if !validation.is_valid {
        return options.clone();
    }
    let mut resolved = options.clone();
    resolved.workspace_root = validation
        .full_path
        .map(PathBuf::from)
        .unwrap_or_else(|| full_path(Path::new(last)));
    resolved
}

/// 首次启动的欢迎空目录：`%LOCALAPPDATA%\Augit\Welcome`。
pub fn default_welcome_directory() -> PathBuf {
    local_app_data_dir().join("Augit").join("Welcome")
}

/// 当前可执行文件所在目录（对应 C# `AppContext.BaseDirectory`）。
pub fn application_directory() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// 若首次启动落在程序目录或欢迎目录，改用欢迎空目录并标记 `welcome = true`。
pub fn resolve_launch_workspace(options: &ShellOptions) -> ShellOptions {
    resolve_launch_workspace_in(
        options,
        &application_directory(),
        &default_welcome_directory(),
    )
}

/// 可注入程序目录与欢迎目录的启动解析，便于在没有真实窗口的测试中验证。
pub fn resolve_launch_workspace_in(
    options: &ShellOptions,
    app_directory: &Path,
    welcome_directory: &Path,
) -> ShellOptions {
    if options.workspace_explicit {
        return options.clone();
    }
    let app = normalize_trimmed(app_directory);
    let welcome = normalize_trimmed(welcome_directory);
    let root = normalize_trimmed(&options.workspace_root);
    if !root.eq_ignore_ascii_case(&app) && !root.eq_ignore_ascii_case(&welcome) {
        return options.clone();
    }
    if std::fs::create_dir_all(welcome_directory).is_err() {
        return options.clone();
    }
    let mut resolved = options.clone();
    resolved.workspace_root = full_path(welcome_directory);
    resolved.welcome = true;
    resolved
}

fn normalize_trimmed(path: &Path) -> String {
    let full = full_path(path).to_string_lossy().into_owned();
    let trimmed = full.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        full
    } else if trimmed.len() == 2 && trimmed.ends_with(':') {
        format!("{trimmed}\\")
    } else {
        trimmed.to_owned()
    }
}

/// 记录最近工作区；欢迎页、场景和隔离实例不写用户设置。
pub fn remember_opened_workspace(options: &ShellOptions) -> std::io::Result<()> {
    if options.has_isolated_state()
        || options.welcome
        || options
            .scene
            .as_deref()
            .is_some_and(|value| !value.is_empty())
        || options.workspace_root.as_os_str().is_empty()
    {
        return Ok(());
    }
    SettingsStore::new(options.settings_file.clone()).remember_workspace(&options.workspace_root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::full_path;

    fn workspace_settings(last: Option<&Path>) -> ApplicationSettings {
        ApplicationSettings {
            last_workspace: last.map(|path| path.to_string_lossy().into_owned()),
            theme: "Dark".to_owned(),
            ..ApplicationSettings::default()
        }
    }

    #[test]
    fn explicit_workspace_beats_saved_last_workspace() {
        let explicit = tempfile::tempdir().expect("显式目录");
        let last = tempfile::tempdir().expect("最近目录");
        let options = ShellOptions::parse_strings(&[
            "--workspace".to_owned(),
            explicit.path().to_string_lossy().into_owned(),
        ])
        .expect("参数");
        let resolved = resolve_workspace(&options, &workspace_settings(Some(last.path())));
        assert_eq!(resolved.workspace_root, full_path(explicit.path()));
        assert_ne!(resolved.workspace_root, full_path(last.path()));
    }

    #[test]
    fn saved_workspace_restores_when_valid_and_missing_path_falls_back_to_cwd() {
        let last = tempfile::tempdir().expect("最近目录");
        let options = ShellOptions::parse(&[] as &[&str]).expect("参数");
        assert!(!options.workspace_explicit);
        let resolved = resolve_workspace(&options, &workspace_settings(Some(last.path())));
        assert_eq!(resolved.workspace_root, full_path(last.path()));

        let missing = std::env::temp_dir().join(format!(
            "augit-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let resolved = resolve_workspace(&options, &workspace_settings(Some(&missing)));
        assert_eq!(resolved.workspace_root, options.workspace_root);
        assert_eq!(
            resolve_workspace(&options, &ApplicationSettings::default()).workspace_root,
            options.workspace_root
        );
    }

    #[test]
    fn first_launch_in_application_or_welcome_directory_uses_welcome_directory() {
        let app = tempfile::tempdir().expect("程序目录");
        let welcome = tempfile::tempdir().expect("欢迎目录");
        let options = ShellOptions::parse(&["--workspace", app.path().to_str().expect("路径")])
            .expect("参数");
        let resolved = resolve_launch_workspace_in(&options, app.path(), welcome.path());
        assert_eq!(resolved.workspace_root, full_path(app.path()));
        assert!(!resolved.welcome, "显式工作区不被欢迎页规则改写");

        let mut options = ShellOptions::parse(&[] as &[&str]).expect("参数");
        options.workspace_root = app.path().to_path_buf();
        let resolved = resolve_launch_workspace_in(&options, app.path(), welcome.path());
        assert_eq!(resolved.workspace_root, full_path(welcome.path()));
        assert!(resolved.welcome);

        options.workspace_root = welcome.path().to_path_buf();
        let resolved = resolve_launch_workspace_in(&options, app.path(), welcome.path());
        assert!(resolved.welcome);

        let other = tempfile::tempdir().expect("项目目录");
        options.workspace_root = other.path().to_path_buf();
        let resolved = resolve_launch_workspace_in(&options, app.path(), welcome.path());
        assert_eq!(resolved.workspace_root, full_path(other.path()));
        assert!(!resolved.welcome);
    }

    #[test]
    fn explicit_workspace_and_restored_last_workspace_do_not_become_welcome() {
        let app = tempfile::tempdir().expect("程序目录");
        let welcome = tempfile::tempdir().expect("欢迎目录");
        let project = tempfile::tempdir().expect("项目目录");
        let mut settings = workspace_settings(Some(project.path()));
        let mut options = ShellOptions::parse(&[] as &[&str]).expect("参数");
        options = resolve_workspace(&options, &settings);
        let resolved = resolve_launch_workspace_in(&options, app.path(), welcome.path());
        assert_eq!(resolved.workspace_root, full_path(project.path()));
        assert!(!resolved.welcome);

        // 旧版本可能把发布目录记作最近目录：未显式指定时也应进入欢迎页。
        settings.last_workspace = Some(app.path().to_string_lossy().into_owned());
        options = resolve_workspace(&options, &settings);
        let resolved = resolve_launch_workspace_in(&options, app.path(), welcome.path());
        assert_eq!(resolved.workspace_root, full_path(welcome.path()));
        assert!(resolved.welcome);
    }

    #[test]
    fn theme_resolution_preserves_mode_for_system_broadcast() {
        let settings = workspace_settings(None);
        let mut options = ShellOptions::parse(&["--theme", "light"]).expect("参数");
        let mode = resolve_theme(&mut options, &settings, Some(true));
        assert_eq!(mode, "light");
        assert_eq!(options.theme_mode, "light");
        assert_eq!(options.theme.as_deref(), Some("light"));

        let mut options = ShellOptions::parse(&[] as &[&str]).expect("参数");
        let mode = resolve_theme(&mut options, &settings, Some(true));
        assert_eq!(mode, "Dark");
        assert_eq!(options.theme_mode, "Dark");
        assert_eq!(options.theme.as_deref(), Some("Dark"));
    }

    #[test]
    fn load_and_remember_use_explicit_isolated_settings_file() {
        let temp = tempfile::tempdir().expect("隔离目录");
        let settings_file = temp.path().join("audit").join("settings.json");
        let workspace = tempfile::tempdir().expect("项目目录");
        let store = SettingsStore::new(Some(settings_file.clone()));
        store
            .save(&ApplicationSettings {
                theme: "Dark".to_owned(),
                last_workspace: Some(workspace.path().to_string_lossy().into_owned()),
                ..ApplicationSettings::default()
            })
            .expect("写设置");
        let loaded = load_settings(Some(&settings_file));
        assert_eq!(loaded.theme, "Dark");
        assert_eq!(
            loaded.last_workspace.as_deref(),
            Some(workspace.path().to_string_lossy().as_ref())
        );

        let mut options = ShellOptions::parse(&[
            "--workspace",
            workspace.path().to_str().expect("路径"),
            "--settings-file",
            settings_file.to_str().expect("路径"),
        ])
        .expect("参数");
        remember_opened_workspace(&options).expect("记录工作区");
        // 隔离实例不得写入最近工作区或用户窗口状态。
        assert!(SettingsStore::new(Some(settings_file))
            .load()
            .recent_workspaces
            .is_empty());

        options.welcome = true;
        remember_opened_workspace(&options).expect("欢迎页跳过");
    }
}
