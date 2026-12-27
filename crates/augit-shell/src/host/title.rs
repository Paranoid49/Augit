//! 原生窗口标题解析。

use crate::options::ShellOptions;

/// 项目窗口显示工作区目录名；欢迎页和视觉稿场景保留产品名。
pub fn resolve(options: &ShellOptions) -> String {
    resolve_parts(
        &options.workspace_root.to_string_lossy(),
        options.welcome,
        options.scene.as_deref(),
        false,
    )
}

/// 纯字符串形式的标题解析，供 main 与测试共享。
pub fn resolve_parts(
    workspace_root: &str,
    welcome: bool,
    scene: Option<&str>,
    settings_window: bool,
) -> String {
    if settings_window {
        return "Settings".to_owned();
    }
    if welcome || scene.is_some_and(|value| !value.is_empty()) {
        return "Augit".to_owned();
    }
    let root = workspace_root.trim_end_matches(['\\', '/']);
    if root.is_empty() {
        return "Augit".to_owned();
    }
    let name = std::path::Path::new(root)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if name.trim().is_empty() {
        "Augit".to_owned()
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_title_uses_workspace_directory_name() {
        assert_eq!(
            resolve_parts(r"D:\github\Augit", false, None, false),
            "Augit"
        );
        assert_eq!(
            resolve_parts(r"D:\github\Augit\", false, None, false),
            "Augit"
        );
        assert_eq!(resolve_parts(r"C:\", false, None, false), "Augit");
        assert_eq!(resolve_parts("", false, None, false), "Augit");
    }

    #[test]
    fn welcome_scene_and_settings_titles() {
        assert_eq!(resolve_parts(r"D:\repo", true, None, false), "Augit");
        assert_eq!(
            resolve_parts(r"D:\repo", false, Some("main-project"), false),
            "Augit"
        );
        assert_eq!(resolve_parts(r"D:\repo", false, None, true), "Settings");
        assert_eq!(resolve_parts(r"D:\repo", false, Some(""), false), "repo");
    }
}
