//! 外壳启动参数。默认加载可执行文件旁的 `web` 目录（开发布局下回退到仓库内的同名目录）；
//! `--mockups` 改为加载 HTML 视觉稿，使视觉稿可以在原生窗口内直接渲染。

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// 外壳启动参数。字段保持与 C# `ShellOptions` 相同的语义。
#[derive(Debug, Clone, PartialEq)]
pub struct ShellOptions {
    pub web_root: PathBuf,
    pub workspace_root: PathBuf,
    pub scene: Option<String>,
    pub theme: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub show_frame: bool,
    pub pixel_exact: bool,
    pub no_session_restore: bool,
    pub open_document: Option<String>,
    pub blame_document: Option<String>,
    pub file_history_document: Option<String>,
    pub conflict_document: Option<String>,
    pub diff_document: Option<String>,
    pub dpi: Option<i32>,
    pub browser_arguments: Option<String>,
    /// 命令行是否显式指定了工作区；只有未指定时才恢复设置里的上次目录。
    pub workspace_explicit: bool,
    /// 首次启动进入欢迎空目录时为 true。
    pub welcome: bool,
    /// 主题模式（`System` / `Light` / `Dark`）；`theme` 是解析后的生效主题。
    pub theme_mode: String,
    /// 审计隔离用的显式设置文件。
    pub settings_file: Option<PathBuf>,
    /// 审计隔离用的显式 WebView2 用户数据目录。
    pub user_data_folder: Option<PathBuf>,
}

impl ShellOptions {
    /// 解析命令行（不含可执行文件自身）。
    pub fn parse<I, S>(arguments: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let arguments: Vec<String> = arguments
            .into_iter()
            .map(|value| value.as_ref().to_owned())
            .collect();
        Self::parse_strings(&arguments)
    }

    /// 解析已经收集为 `String` 的命令行。支持 `&[String]` 与 `&[&str]` 的便捷入口。
    pub fn parse_strings(arguments: &[String]) -> Result<Self, String> {
        let mut web_root: Option<PathBuf> = None;
        let mut workspace_root: Option<PathBuf> = None;
        let mut positional_workspace: Option<PathBuf> = None;
        let mut workspace_explicit = false;
        let mut scene = None;
        let mut theme = None;
        let mut width_text: Option<String> = None;
        let mut height_text: Option<String> = None;
        let mut mockups = false;
        let mut show_frame = true;
        let mut pixel_exact = false;
        let mut no_session_restore = false;
        let mut open_document = None;
        let mut blame_document = None;
        let mut file_history_document = None;
        let mut conflict_document = None;
        let mut diff_document = None;
        let mut dpi = None;
        let mut browser_arguments = None;
        let mut settings_file = None;
        let mut user_data_folder = None;

        let mut index = 0;
        while index < arguments.len() {
            let argument = arguments[index].as_str();
            match argument {
                "--web-root" => {
                    web_root = Some(PathBuf::from(next(arguments, &mut index, argument)?));
                }
                "--workspace" => {
                    workspace_root = Some(PathBuf::from(next(arguments, &mut index, argument)?));
                    workspace_explicit = true;
                }
                "--mockups" => mockups = true,
                "--scene" => scene = Some(next(arguments, &mut index, argument)?.to_owned()),
                "--theme" => theme = Some(next(arguments, &mut index, argument)?.to_owned()),
                "--width" => {
                    width_text = Some(next(arguments, &mut index, argument)?.to_owned());
                }
                "--height" => {
                    height_text = Some(next(arguments, &mut index, argument)?.to_owned());
                }
                "--no-frame" => show_frame = false,
                "--pixel-exact" => pixel_exact = true,
                "--no-session-restore" => no_session_restore = true,
                "--open" => {
                    open_document = Some(next(arguments, &mut index, argument)?.to_owned());
                }
                "--blame" => {
                    blame_document = Some(next(arguments, &mut index, argument)?.to_owned());
                }
                "--file-history" => {
                    file_history_document = Some(next(arguments, &mut index, argument)?.to_owned());
                }
                "--conflict" => {
                    conflict_document = Some(next(arguments, &mut index, argument)?.to_owned());
                }
                "--diff" => {
                    diff_document = Some(next(arguments, &mut index, argument)?.to_owned());
                }
                "--browser-args" => {
                    browser_arguments = Some(next(arguments, &mut index, argument)?.to_owned());
                }
                "--settings-file" => {
                    settings_file = Some(parse_absolute_path(arguments, &mut index, argument)?);
                }
                "--user-data-folder" => {
                    user_data_folder = Some(parse_absolute_path(arguments, &mut index, argument)?);
                }
                "--dpi" => {
                    let text = next(arguments, &mut index, argument)?;
                    let parsed = text
                        .trim()
                        .parse::<i32>()
                        .ok()
                        .filter(|value| (72..=480).contains(value))
                        .ok_or_else(|| "--dpi 必须是 72 到 480 之间的整数。".to_owned())?;
                    dpi = Some(parsed);
                }
                _ => {
                    if argument.is_empty()
                        || argument.starts_with('-')
                        || workspace_explicit
                        || positional_workspace.is_some()
                    {
                        return Err(format!("未知的启动参数：{argument}"));
                    }
                    positional_workspace = Some(PathBuf::from(argument));
                    workspace_explicit = true;
                }
            }
            index += 1;
        }

        let root = match web_root {
            Some(value) => full_path(&value),
            None => find_default_web_root(mockups).ok_or_else(|| {
                "未能从可执行文件位置定位界面资源目录，请使用 --web-root 指定。".to_owned()
            })?,
        };
        let cwd = std::env::current_dir().map_err(|error| format!("读取当前目录失败：{error}"))?;
        let workspace = full_path(
            workspace_root
                .as_deref()
                .or(positional_workspace.as_deref())
                .unwrap_or(cwd.as_path()),
        );
        let width = width_text
            .as_deref()
            .map(|value| parse_size(value, "--width"))
            .transpose()?;
        let height = height_text
            .as_deref()
            .map(|value| parse_size(value, "--height"))
            .transpose()?;

        Ok(Self {
            web_root: root,
            workspace_root: workspace,
            scene,
            theme,
            width,
            height,
            show_frame,
            pixel_exact,
            no_session_restore,
            open_document,
            blame_document,
            file_history_document,
            conflict_document,
            diff_document,
            dpi,
            browser_arguments,
            workspace_explicit,
            welcome: false,
            theme_mode: "System".to_owned(),
            settings_file,
            user_data_folder,
        })
    }

    /// 是否显式使用隔离状态；这些实例不得激活或覆盖用户窗口登记。
    pub fn has_isolated_state(&self) -> bool {
        self.settings_file.is_some() || self.user_data_folder.is_some()
    }

    /// 是否尝试复用同工作区的已有窗口。
    pub fn should_reuse_workspace_window(&self) -> bool {
        self.scene.as_deref().map_or(true, str::is_empty) && !self.has_isolated_state()
    }

    /// 解析 WebView2 用户数据目录：显式目录优先，否则用固定默认会话目录。
    pub fn resolve_webview_data_folder(explicit_user_data_folder: Option<&Path>) -> PathBuf {
        if let Some(folder) =
            explicit_user_data_folder.filter(|value| !value.as_os_str().is_empty())
        {
            return full_path(folder);
        }
        local_app_data_dir()
            .join("Augit")
            .join("WebView2")
            .join("Shell")
            .join("Session")
    }

    /// 只有默认规则下才清理历史会话目录；显式目录的归属无法推断。
    pub fn should_clean_default_webview_sessions(explicit_user_data_folder: Option<&Path>) -> bool {
        explicit_user_data_folder.map_or(true, |value| value.as_os_str().is_empty())
    }
}

fn next(arguments: &[String], index: &mut usize, name: &str) -> Result<String, String> {
    if *index + 1 >= arguments.len() {
        return Err(format!("{name} 缺少取值。"));
    }
    *index += 1;
    Ok(arguments[*index].clone())
}

/// 隔离路径必须是完全绝对路径：相对、驱动器相对或根相对路径会随当前目录漂移。
fn parse_absolute_path(
    arguments: &[String],
    index: &mut usize,
    name: &str,
) -> Result<PathBuf, String> {
    let value = next(arguments, index, name)?;
    if value.trim().is_empty() || !Path::new(&value).is_absolute() {
        return Err(format!("{name} 必须是完全绝对路径。"));
    }
    Ok(full_path(Path::new(&value)))
}

fn parse_size(value: &str, name: &str) -> Result<i32, String> {
    value
        .trim()
        .parse::<i32>()
        .ok()
        .filter(|parsed| *parsed >= 320)
        .ok_or_else(|| format!("{name} 必须是大于等于 320 的整数。"))
}

/// 不访问文件系统的完整路径归一化，等价于 `Path.GetFullPath` 的词法部分。
pub fn full_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// 当前用户的本地应用数据目录。
pub fn local_app_data_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
        return PathBuf::from(profile).join("AppData").join("Local");
    }
    std::env::temp_dir()
}

/// 解析界面资源目录：先在可执行文件旁查找发布布局，其次回退到仓库根目录的开发布局。
pub fn find_default_web_root(mockups: bool) -> Option<PathBuf> {
    let start = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let relative = if mockups { "docs/ux-mockups" } else { "web" };
    find_ancestor_directory(&start, Path::new(relative), "Augit.slnx")
}

/// 相对起始目录向上查找候选目录；只有到达仓库根目录（含标记文件）才继续使用该候选。
pub fn find_ancestor_directory(
    start_directory: &Path,
    candidate_relative: &Path,
    repository_marker: &str,
) -> Option<PathBuf> {
    let mut directory = Some(full_path(start_directory));
    while let Some(current) = directory {
        let candidate = current.join(candidate_relative);
        if candidate.is_dir() {
            return Some(candidate);
        }
        if current.join(repository_marker).is_file() {
            return None;
        }
        directory = current.parent().map(Path::to_path_buf);
    }
    None
}

/// 把 `OsString` 参数转为解析器接受的形式。Windows 命令行使用 UTF-16，此处只对异常代理项做有损替换。
pub fn arguments_from_os<I>(arguments: I) -> Vec<String>
where
    I: IntoIterator<Item = OsString>,
{
    arguments
        .into_iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_use_repository_web_root_and_current_directory() {
        let options = ShellOptions::parse(&[] as &[&str]).expect("默认参数");
        assert_eq!(
            options.web_root,
            full_path(&find_default_web_root(false).expect("默认 web 根"))
        );
        assert_eq!(
            options.workspace_root,
            full_path(&std::env::current_dir().expect("当前目录"))
        );
        assert!(!options.workspace_explicit);
        assert!(options.welcome == false);
        assert!(options.theme.is_none());
        assert_eq!(options.theme_mode, "System");
        assert!(options.width.is_none() && options.height.is_none() && options.dpi.is_none());
        assert!(options.show_frame);
        assert!(!options.pixel_exact && !options.no_session_restore);
        assert!(options.scene.is_none());
        assert!(options.open_document.is_none());
        assert!(options.browser_arguments.is_none());
        assert!(options.settings_file.is_none() && options.user_data_folder.is_none());
        assert!(options.has_isolated_state() == false);
        assert!(options.should_reuse_workspace_window());
    }

    #[test]
    fn all_documented_switches_parse_into_fields() {
        let temp = tempfile::tempdir().expect("临时目录");
        let web = temp.path().join("web-custom");
        let workspace = temp.path().join("work");
        let settings = temp.path().join("settings.json");
        let data = temp.path().join("webview");
        let options = ShellOptions::parse(&[
            "--web-root".to_owned(),
            web.to_string_lossy().into_owned(),
            "--workspace".to_owned(),
            workspace.to_string_lossy().into_owned(),
            "--mockups".to_owned(),
            "--scene".to_owned(),
            "search".to_owned(),
            "--theme".to_owned(),
            "dark".to_owned(),
            "--width".to_owned(),
            "1440".to_owned(),
            "--height".to_owned(),
            "900".to_owned(),
            "--no-frame".to_owned(),
            "--pixel-exact".to_owned(),
            "--no-session-restore".to_owned(),
            "--open".to_owned(),
            "a.rs".to_owned(),
            "--blame".to_owned(),
            "b.rs".to_owned(),
            "--file-history".to_owned(),
            "c.rs".to_owned(),
            "--conflict".to_owned(),
            "d.rs".to_owned(),
            "--diff".to_owned(),
            "e.rs".to_owned(),
            "--browser-args".to_owned(),
            "--disable-gpu".to_owned(),
            "--dpi".to_owned(),
            "144".to_owned(),
            "--settings-file".to_owned(),
            settings.to_string_lossy().into_owned(),
            "--user-data-folder".to_owned(),
            data.to_string_lossy().into_owned(),
        ])
        .expect("完整参数");
        assert_eq!(options.web_root, full_path(&web));
        assert_eq!(options.workspace_root, full_path(&workspace));
        assert!(options.workspace_explicit);
        assert_eq!(options.scene.as_deref(), Some("search"));
        assert_eq!(options.theme.as_deref(), Some("dark"));
        assert_eq!((options.width, options.height), (Some(1440), Some(900)));
        assert!(!options.show_frame);
        assert!(options.pixel_exact && options.no_session_restore);
        assert_eq!(options.open_document.as_deref(), Some("a.rs"));
        assert_eq!(options.blame_document.as_deref(), Some("b.rs"));
        assert_eq!(options.file_history_document.as_deref(), Some("c.rs"));
        assert_eq!(options.conflict_document.as_deref(), Some("d.rs"));
        assert_eq!(options.diff_document.as_deref(), Some("e.rs"));
        assert_eq!(options.browser_arguments.as_deref(), Some("--disable-gpu"));
        assert_eq!(options.dpi, Some(144));
        assert_eq!(
            options.settings_file.as_deref(),
            Some(full_path(&settings).as_path())
        );
        assert_eq!(
            options.user_data_folder.as_deref(),
            Some(full_path(&data).as_path())
        );
        assert!(options.has_isolated_state());
        assert!(!options.should_reuse_workspace_window());
    }

    #[test]
    fn mockups_default_uses_ux_mockups_directory() {
        let options = ShellOptions::parse(&["--mockups"]).expect("视觉稿参数");
        assert!(options
            .web_root
            .ends_with(Path::new("docs").join("ux-mockups")));
        assert!(options.web_root.is_dir());
    }

    #[test]
    fn positional_workspace_and_explicit_workspace_are_mutually_exclusive() {
        let temp = tempfile::tempdir().expect("临时目录");
        let directory = temp.path().to_string_lossy().into_owned();
        let positional = ShellOptions::parse(&[directory.as_str()]).expect("位置参数");
        assert!(positional.workspace_explicit);
        assert_eq!(positional.workspace_root, full_path(temp.path()));
        let explicit = ShellOptions::parse(&["--workspace", directory.as_str()]).expect("显式参数");
        assert_eq!(explicit.workspace_root, positional.workspace_root);
        assert!(
            ShellOptions::parse(&["--workspace", directory.as_str(), directory.as_str()]).is_err()
        );
        assert!(ShellOptions::parse(&[directory.as_str(), directory.as_str()]).is_err());
    }

    #[test]
    fn unknown_empty_and_missing_value_arguments_report_errors() {
        for arguments in [
            vec!["--unknown"],
            vec!["--theme"],
            vec!["--web-root"],
            vec!["--width"],
            vec!["--dpi"],
            vec!["--open"],
            vec!["--browser-args"],
            vec![""],
            vec!["-x"],
            vec!["--"],
        ] {
            assert!(ShellOptions::parse(&arguments).is_err(), "{arguments:?}");
        }
        assert!(ShellOptions::parse(&["--theme"])
            .unwrap_err()
            .contains("缺少取值"));
        assert!(ShellOptions::parse(&["--bogus"])
            .unwrap_err()
            .contains("未知的启动参数"));
    }

    #[test]
    fn size_and_dpi_range_validation_matches_csharp() {
        for bad in ["319", "0", "-1", "abc", "320.5", ""] {
            assert!(ShellOptions::parse(&["--width", bad]).is_err());
            assert!(ShellOptions::parse(&["--height", bad]).is_err());
        }
        assert_eq!(
            ShellOptions::parse(&["--width", " 320 ", "--height", "2160"])
                .unwrap()
                .width,
            Some(320)
        );
        for bad in ["71", "481", "0", "abc", "96.5", ""] {
            assert!(ShellOptions::parse(&["--dpi", bad]).is_err());
        }
        assert_eq!(ShellOptions::parse(&["--dpi", "72"]).unwrap().dpi, Some(72));
        assert_eq!(
            ShellOptions::parse(&["--dpi", "480"]).unwrap().dpi,
            Some(480)
        );
    }

    #[test]
    fn isolated_paths_require_fully_qualified_absolute_paths() {
        for bad in [
            "",
            "   ",
            "relative/settings.json",
            r"\root-relative\settings.json",
            r"C:drive-relative\settings.json",
        ] {
            assert!(
                ShellOptions::parse(&["--settings-file", bad]).is_err(),
                "settings={bad}"
            );
            assert!(
                ShellOptions::parse(&["--user-data-folder", bad]).is_err(),
                "data={bad}"
            );
        }
        assert!(ShellOptions::parse(&["--settings-file"]).is_err());
        assert!(ShellOptions::parse(&["--user-data-folder"]).is_err());
        let absolute = full_path(&std::env::temp_dir())
            .join("audit")
            .join("settings.json");
        let parsed = ShellOptions::parse(&["--settings-file", absolute.to_str().expect("路径")])
            .expect("绝对路径");
        assert_eq!(
            parsed.settings_file.as_deref(),
            Some(full_path(&absolute).as_path())
        );
        assert!(parsed.has_isolated_state());
        assert!(!parsed.should_reuse_workspace_window());
    }

    #[test]
    fn scene_still_skips_window_reuse_but_is_not_isolated() {
        let scene = ShellOptions::parse(&["--scene", "main-project"]).expect("场景");
        assert!(!scene.should_reuse_workspace_window());
        assert!(!scene.has_isolated_state());
    }

    #[test]
    fn webview_data_folder_defaults_under_local_app_data_and_explicit_is_full() {
        let expected = local_app_data_dir()
            .join("Augit")
            .join("WebView2")
            .join("Shell")
            .join("Session");
        assert_eq!(ShellOptions::resolve_webview_data_folder(None), expected);
        assert!(ShellOptions::should_clean_default_webview_sessions(None));
        assert!(ShellOptions::should_clean_default_webview_sessions(Some(
            Path::new("")
        )));
        let temp = tempfile::tempdir().expect("临时目录");
        let explicit = temp.path().join("audit").join("webview");
        assert_eq!(
            ShellOptions::resolve_webview_data_folder(Some(&explicit)),
            full_path(&explicit)
        );
        assert!(!ShellOptions::should_clean_default_webview_sessions(Some(
            &explicit
        )));
    }

    #[test]
    fn lexically_normalizes_parent_components_without_touching_disk() {
        let temp = tempfile::tempdir().expect("临时目录");
        let nested = temp.path().join("a").join("b").join("..").join("c");
        let normalized = full_path(&nested);
        assert_eq!(normalized, full_path(&temp.path().join("a").join("c")));
    }

    #[test]
    fn ancestor_lookup_prefers_adjacent_release_then_repository_root_only() {
        let temp = tempfile::tempdir().expect("临时目录");
        let app = temp.path().join("app");
        std::fs::create_dir_all(app.join("web")).expect("发布资源");
        assert_eq!(
            find_ancestor_directory(&app, Path::new("web"), "Augit.slnx"),
            Some(app.join("web"))
        );
        let elsewhere = temp.path().join("other");
        std::fs::create_dir_all(&elsewhere).expect("无关目录");
        assert_eq!(
            find_ancestor_directory(&elsewhere, Path::new("web"), "Augit.slnx"),
            None
        );
    }
}
