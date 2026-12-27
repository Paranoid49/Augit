//! Conventional Commits 的用户手工输入兜底校验。

use serde::{Deserialize, Serialize};

/// 提交信息校验结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitValidationResult {
    pub is_valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

impl GitCommitValidationResult {
    pub fn valid() -> Self {
        Self {
            is_valid: true,
            error_message: None,
        }
    }

    pub fn invalid(error_message: impl Into<String>) -> Self {
        Self {
            is_valid: false,
            error_message: Some(error_message.into()),
        }
    }
}

/// 校验用户手工输入的提交信息是否符合 Conventional Commits 1.0.0 的兜底规则。
pub fn validate_conventional_commit(message: Option<&str>) -> GitCommitValidationResult {
    let Some(message) = message else {
        return GitCommitValidationResult::invalid("提交信息不能为空。");
    };
    if message.trim().is_empty() {
        return GitCommitValidationResult::invalid("提交信息不能为空。");
    }

    let normalized = message.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    if !is_conventional_header(lines[0]) {
        return GitCommitValidationResult::invalid(
            "提交标题必须符合 type(scope)!: description 或对应的不带 scope、破坏性标记形式。",
        );
    }
    if lines.len() > 1 && !lines[1].is_empty() {
        return GitCommitValidationResult::invalid("提交正文必须与标题之间保留一个空行。");
    }
    for line in lines.iter().skip(2) {
        if (line.starts_with("BREAKING CHANGE") || line.starts_with("BREAKING-CHANGE"))
            && !is_breaking_footer(line)
        {
            return GitCommitValidationResult::invalid(
                "破坏性变更 footer 必须使用 BREAKING CHANGE: description 格式。",
            );
        }
    }
    GitCommitValidationResult::valid()
}

/// 等价于 C# 正则 `^[^\s():!]+(?:\([^()\r\n]+\))?!?: \S.*$`。
fn is_conventional_header(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0usize;
    while index < chars.len()
        && !chars[index].is_whitespace()
        && !matches!(chars[index], '(' | ')' | ':' | '!')
    {
        index += 1;
    }
    if index == 0 {
        return false;
    }
    // 可选 scope：至少一个非括号、非换行字符。
    if index < chars.len() && chars[index] == '(' {
        let mut cursor = index + 1;
        let scope_start = cursor;
        while cursor < chars.len() && !matches!(chars[cursor], '(' | ')' | '\r' | '\n') {
            cursor += 1;
        }
        if cursor == scope_start || cursor >= chars.len() || chars[cursor] != ')' {
            return false;
        }
        index = cursor + 1;
    }
    if index < chars.len() && chars[index] == '!' {
        index += 1;
    }
    if index + 1 >= chars.len() || chars[index] != ':' || chars[index + 1] != ' ' {
        return false;
    }
    let description = &chars[index + 2..];
    !description.is_empty() && !description[0].is_whitespace()
}

/// 等价于 `^(?:BREAKING CHANGE|BREAKING-CHANGE): \S.*$`。
fn is_breaking_footer(line: &str) -> bool {
    let Some(rest) = line
        .strip_prefix("BREAKING CHANGE: ")
        .or_else(|| line.strip_prefix("BREAKING-CHANGE: "))
    else {
        return false;
    };
    rest.chars().next().is_some_and(|c| !c.is_whitespace())
}
