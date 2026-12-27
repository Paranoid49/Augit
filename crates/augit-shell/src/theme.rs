//! 主题取值规则：设置模式、生效主题与网页查询值之间的纯函数换算。

/// 系统深色检测结果到生效主题的换算；检测失败按非深色处理。
pub fn from_system_dark(is_dark: Option<bool>) -> &'static str {
    if is_dark == Some(true) {
        "Dark"
    } else {
        "Light"
    }
}

/// 按设置模式解析当前生效主题。
pub fn resolve_mode(mode: &str, system_is_dark: Option<bool>) -> &'static str {
    match mode.trim().to_lowercase().as_str() {
        "dark" => "Dark",
        "light" => "Light",
        _ => from_system_dark(system_is_dark),
    }
}

/// 启动时解析生效主题：命令行显式值优先，其次设置；System 跟随 Windows。
///
/// 命令行显式值保留原样（审计允许传入任意主题名），设置值归一化为首字母大写。
pub fn resolve_effective_theme(
    explicit_theme: Option<&str>,
    configured_theme: &str,
    system_is_dark: Option<bool>,
) -> String {
    if let Some(theme) = explicit_theme.filter(|value| !value.is_empty()) {
        return theme.to_owned();
    }
    if configured_theme.eq_ignore_ascii_case("Dark") {
        return "Dark".to_owned();
    }
    if configured_theme.eq_ignore_ascii_case("Light") {
        return "Light".to_owned();
    }
    from_system_dark(system_is_dark).to_owned()
}

/// 生效主题到网页层 URL 查询值（小写）。
pub fn query_value(theme: &str) -> String {
    theme.trim().to_lowercase()
}

/// 主题对应的窗口表面色（网页层 `body` 的 `--augit-chrome`）。
pub fn surface_color(theme: &str) -> (u8, u8, u8) {
    if theme.trim().eq_ignore_ascii_case("Dark") {
        (0x26, 0x28, 0x2C)
    } else {
        (0xE9, 0xEA, 0xEE)
    }
}

/// `WM_SETTINGCHANGE` 的区域名是否表示应用模式变化。
pub fn is_immersive_color_set(area: Option<&str>) -> bool {
    area == Some("ImmersiveColorSet")
}

/// 系统应用模式变化后应生效的主题；不跟随系统或主题未变化时返回 `None`。
pub fn next_on_system_change(
    configured_mode: &str,
    system_is_dark: Option<bool>,
    current_theme: &str,
) -> Option<&'static str> {
    if !configured_mode.trim().eq_ignore_ascii_case("System") {
        return None;
    }
    let next = from_system_dark(system_is_dark);
    if next == current_theme {
        None
    } else {
        Some(next)
    }
}

/// 读取 Windows 的“应用模式”设置；返回 `None` 表示键或值不可用，调用方按浅色处理。
#[cfg(windows)]
pub fn detect_system_dark() -> Option<bool> {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        REG_DWORD, REG_VALUE_TYPE,
    };

    const PERSONALIZE: windows::core::PCWSTR =
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    unsafe {
        let mut key = HKEY::default();
        let opened = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PERSONALIZE,
            Some(0),
            KEY_QUERY_VALUE,
            &mut key,
        );
        if opened != ERROR_SUCCESS {
            return None;
        }
        let mut value: u32 = 0;
        let mut value_type = REG_VALUE_TYPE::default();
        let mut size = std::mem::size_of::<u32>() as u32;
        let queried = RegQueryValueExW(
            key,
            w!("AppsUseLightTheme"),
            None,
            Some(&mut value_type),
            Some((&mut value as *mut u32).cast::<u8>()),
            Some(&mut size),
        );
        let _ = RegCloseKey(key);
        if queried == ERROR_SUCCESS
            && value_type == REG_DWORD
            && size == std::mem::size_of::<u32>() as u32
        {
            Some(value == 0)
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn detect_system_dark() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_colors_match_stylesheet_chrome_tokens() {
        assert_eq!(surface_color("Dark"), (0x26, 0x28, 0x2C));
        assert_eq!(surface_color("Light"), (0xE9, 0xEA, 0xEE));
        assert_eq!(surface_color("system"), (0xE9, 0xEA, 0xEE));
        let css = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/mockup.css"),
        )
        .expect("读取 mockup.css");
        let lower = css.to_lowercase();
        assert!(lower.contains("--augit-chrome: #e9eaee;"));
        assert!(lower.contains("--augit-chrome: #26282c;"));
    }

    #[test]
    fn system_dark_detection_maps_to_effective_theme() {
        assert_eq!(from_system_dark(Some(true)), "Dark");
        assert_eq!(from_system_dark(Some(false)), "Light");
        assert_eq!(from_system_dark(None), "Light");
    }

    #[test]
    fn configured_modes_resolve_to_canonical_theme() {
        assert_eq!(resolve_effective_theme(None, "Dark", Some(false)), "Dark");
        assert_eq!(resolve_effective_theme(None, "light", None), "Light");
        assert_eq!(resolve_effective_theme(None, "System", Some(true)), "Dark");
        assert_eq!(resolve_effective_theme(Some("dark"), "Light", None), "dark");
        assert_eq!(resolve_effective_theme(Some(""), "Dark", None), "Dark");
        assert_eq!(
            resolve_effective_theme(Some("Sepia"), "Dark", None),
            "Sepia"
        );
        assert_eq!(resolve_mode(" SYSTEM ", Some(true)), "Dark");
    }

    #[test]
    fn query_value_is_lowercase_and_trimmed() {
        assert_eq!(query_value("Dark"), "dark");
        assert_eq!(query_value("Light"), "light");
        assert_eq!(query_value("  DARK "), "dark");
        assert_eq!(query_value("System"), "system");
    }

    #[test]
    fn only_immersive_color_set_triggers_theme_follow() {
        assert!(is_immersive_color_set(Some("ImmersiveColorSet")));
        assert!(!is_immersive_color_set(Some("Environment")));
        assert!(!is_immersive_color_set(Some("immersivecolorset")));
        assert!(!is_immersive_color_set(Some("")));
        assert!(!is_immersive_color_set(None));
    }

    #[test]
    fn system_change_follows_only_system_mode_and_real_changes() {
        assert_eq!(
            next_on_system_change("System", Some(true), "Light"),
            Some("Dark")
        );
        assert_eq!(
            next_on_system_change("System", Some(false), "Dark"),
            Some("Light")
        );
        assert_eq!(next_on_system_change("Light", Some(true), "Light"), None);
        assert_eq!(next_on_system_change("Dark", Some(false), "Dark"), None);
        assert_eq!(next_on_system_change("System", Some(true), "Dark"), None);
        assert_eq!(
            next_on_system_change("system", Some(true), "Light"),
            Some("Dark")
        );
        assert_eq!(next_on_system_change(" LIGHT ", Some(true), "Light"), None);
        assert_eq!(next_on_system_change("System", None, "Dark"), Some("Light"));
        assert_eq!(next_on_system_change("System", None, "Light"), None);
    }
}
