//! 输出脱敏：不把 URL 凭据、常见密钥字段和 Authorization 头带入界面。

use std::sync::LazyLock;

use regex::Regex;

static URL_CREDENTIALS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?<scheme>\b(?:https?|ssh)://)[^\s/@]+(?::[^\s/@]*)?@")
        .expect("URL 凭据正则必须合法")
});

static NAMED_SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?<name>\b(?:access[_-]?token|api[_-]?key|password|passwd|secret|token)\b\s*[:=]\s*)(?<value>[^\s&;]+)",
    )
    .expect("敏感字段正则必须合法")
});

static AUTHORIZATION_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?<name>\bAuthorization\s*:\s*(?:Basic|Bearer)\s+)(?<value>[^\s]+)")
        .expect("Authorization 正则必须合法")
});

/// 脱敏 Git 输出并去除首尾空白。
pub fn sanitize_output(output: Option<&str>) -> String {
    let Some(output) = output else {
        return String::new();
    };
    if output.trim().is_empty() {
        return String::new();
    }
    let sanitized = URL_CREDENTIALS.replace_all(output, "${scheme}***@");
    let sanitized = AUTHORIZATION_HEADER.replace_all(&sanitized, "Authorization: ***");
    let sanitized = NAMED_SECRET.replace_all(&sanitized, "${name}***");
    sanitized.trim().to_owned()
}
