//! 主界面入口 URL 与查询参数构造。

use crate::options::ShellOptions;
use crate::theme::query_value;

/// 主界面入口文档。独立设置子窗本轮不承载，固定加载主界面。
pub const ENTRY_DOCUMENT: &str = "index.html";
/// WebView2 虚拟主机名。
pub const VIRTUAL_HOST: &str = "augit.local";

/// 按 C# `Uri.EscapeDataString` 的 RFC 3986 非保留字符集合编码 UTF-8 字节。
pub fn escape_data_string(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(*byte as char);
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{byte:02X}"));
        }
    }
    encoded
}

fn push_query_part(parts: &mut Vec<String>, name: &str, value: &str) {
    parts.push(format!("{name}={}", escape_data_string(value)));
}

/// 构造 `https://augit.local/index.html` 的查询部分（含 `?`；没有参数时为空）。
pub fn build_query(options: &ShellOptions) -> String {
    let mut parts = Vec::new();
    if let Some(scene) = options.scene.as_deref().filter(|value| !value.is_empty()) {
        push_query_part(&mut parts, "scene", scene);
    }
    if options.welcome {
        parts.push("welcome=1".to_owned());
    }
    if let Some(theme) = options.theme.as_deref().filter(|value| !value.is_empty()) {
        push_query_part(&mut parts, "theme", &query_value(theme));
    }
    if let Some(document) = options
        .open_document
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        push_query_part(&mut parts, "open", document);
    }
    if let Some(document) = options
        .blame_document
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        push_query_part(&mut parts, "blame", document);
    }
    if let Some(document) = options
        .file_history_document
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        push_query_part(&mut parts, "file-history", document);
    }
    if let Some(document) = options
        .conflict_document
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        push_query_part(&mut parts, "conflict", document);
    }
    if let Some(document) = options
        .diff_document
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        push_query_part(&mut parts, "diff", document);
    }
    if options.no_session_restore {
        parts.push("no-session-restore=1".to_owned());
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

/// 完整的主界面 URL。
pub fn build_entry_url(options: &ShellOptions) -> String {
    format!(
        "https://{VIRTUAL_HOST}/{ENTRY_DOCUMENT}{}",
        build_query(options)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(arguments: &[&str]) -> ShellOptions {
        ShellOptions::parse(arguments).expect("解析参数")
    }

    #[test]
    fn percent_encoding_matches_escape_data_string_contract() {
        assert_eq!(escape_data_string("abc-._~XYZ019"), "abc-._~XYZ019");
        assert_eq!(escape_data_string("a b"), "a%20b");
        assert_eq!(
            escape_data_string("src/a b.rs?x=1&y=2#z"),
            "src%2Fa%20b.rs%3Fx%3D1%26y%3D2%23z"
        );
        assert_eq!(escape_data_string("说明.md"), "%E8%AF%B4%E6%98%8E.md");
        assert_eq!(escape_data_string("!*'()"), "%21%2A%27%28%29");
    }

    #[test]
    fn query_contains_all_flags_in_csharp_order() {
        let opts = options(&[
            "--scene",
            "main project",
            "--theme",
            "Dark",
            "--open",
            "src/a b.rs",
            "--blame",
            "说明.md",
            "--file-history",
            "a&b",
            "--conflict",
            "x=y",
            "--diff",
            "p#1",
            "--no-session-restore",
        ]);
        assert_eq!(
            build_query(&opts),
            "?scene=main%20project&theme=dark&open=src%2Fa%20b.rs&blame=%E8%AF%B4%E6%98%8E.md&file-history=a%26b&conflict=x%3Dy&diff=p%231&no-session-restore=1"
        );
    }

    #[test]
    fn welcome_precedes_theme_and_empty_values_are_omitted() {
        let mut opts = options(&["--theme", "  LIGHT ", "--scene", "", "--open", ""]);
        opts.welcome = true;
        assert_eq!(build_query(&opts), "?welcome=1&theme=light");
        assert_eq!(
            build_entry_url(&opts),
            "https://augit.local/index.html?welcome=1&theme=light"
        );
    }

    #[test]
    fn no_query_when_no_switches_present() {
        let opts = options(&[]);
        assert_eq!(build_query(&opts), "");
        assert_eq!(build_entry_url(&opts), "https://augit.local/index.html");
    }
}
