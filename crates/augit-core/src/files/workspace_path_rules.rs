//! 工作区路径的纯词法规范化、越界校验与展开目录整理规则。

use std::collections::HashSet;

/// 工作区边界、相对路径与隐藏 `.git` 条目规则。
///
/// 本模块只处理 Windows 风格的绝对路径字符串，不访问文件系统，也不解析符号链接。
/// 传入的根路径与候选路径应已是绝对路径；相对输入会被视为无效。
pub struct WorkspacePathRules;

impl WorkspacePathRules {
    /// 规范化 Windows 绝对路径中的分隔符、`.` 与 `..`。
    ///
    /// 支持 `C:\...`、UNC `\\server\share\...` 以及 `\\?\` 前缀；盘符根与 UNC 共享根之上
    /// 的 `..` 会被夹在根处。相对路径、仅有盘符的相对路径（如 `C:foo`）、设备路径和含 NUL 的路径返回 `None`。
    pub fn normalize_path(path: &str) -> Option<String> {
        if path.is_empty() || path.contains('\0') || path.trim().is_empty() {
            return None;
        }

        let mut separators = String::with_capacity(path.len());
        for character in path.chars() {
            separators.push(if character == '/' { '\\' } else { character });
        }

        if let Some(rest) = separators.strip_prefix(r"\\?\") {
            if rest.len() >= 4
                && rest
                    .as_bytes()
                    .get(..4)
                    .map(|prefix| prefix.eq_ignore_ascii_case(b"UNC\\"))
                    .unwrap_or(false)
            {
                let mut unc = String::with_capacity(rest.len() - 2);
                unc.push_str(r"\\");
                unc.push_str(&rest[4..]);
                return normalize_drive_or_unc(&unc);
            }
            return normalize_drive_or_unc(rest);
        }
        if separators.starts_with(r"\\.\") {
            return None;
        }
        normalize_drive_or_unc(&separators)
    }

    /// 判断规范化后的候选路径是否位于根路径之内（包含根本身）。
    ///
    /// 比较不区分大小写并检查目录分隔边界，因此 `C:\rootElsewhere` 不属于 `C:\root`。
    pub fn is_within(root_path: &str, candidate_path: &str) -> bool {
        let Some(root) = Self::normalize_path(root_path) else {
            return false;
        };
        let Some(candidate) = Self::normalize_path(candidate_path) else {
            return false;
        };
        is_within_normalized(&root, &candidate)
    }

    /// 判断路径最后一段是否为 `.git`（不区分大小写）。
    ///
    /// 与 .NET `Path.GetFileName` 一致：末尾存在路径分隔符时最后一段为空，不视为 `.git`。
    pub fn is_hidden_git_entry(path: &str) -> bool {
        let name = path.rsplit(['/', '\\']).next().unwrap_or("");
        name.eq_ignore_ascii_case(".git")
    }

    /// 整理最近展开目录列表：忽略空白项、规范化路径、过滤越界项、忽略大小写去重并最多保留 50 项。
    ///
    /// 保持首次出现的顺序；无效或相对路径会被跳过。根路径无效时返回空列表。
    pub fn normalize_expanded_directories<I, S>(root_path: &str, paths: I) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let Some(root) = Self::normalize_path(root_path) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for raw in paths {
            let raw = raw.as_ref();
            if raw.trim().is_empty() {
                continue;
            }
            let Some(path) = Self::normalize_path(raw) else {
                continue;
            };
            if !is_within_normalized(&root, &path) {
                continue;
            }
            if seen.insert(path.to_lowercase()) {
                result.push(path);
                if result.len() == 50 {
                    break;
                }
            }
        }
        result
    }

    /// 将工作区相对路径拼接到根路径，规范化后确认仍在工作区内。
    ///
    /// 空相对路径返回规范化后的根路径。绝对路径、以分隔符开头的根相对路径、带盘符的路径以及
    /// 通过 `..` 越过工作区的路径均返回 `None`。本函数只做词法校验，链接解析由基础设施完成。
    pub fn resolve_relative(root_path: &str, relative_path: &str) -> Option<String> {
        let root = Self::normalize_path(root_path)?;
        if relative_path.is_empty() {
            return Some(root);
        }
        if relative_path.contains('\0') {
            return None;
        }

        let mut relative = String::with_capacity(relative_path.len());
        for character in relative_path.chars() {
            relative.push(if character == '/' { '\\' } else { character });
        }
        if relative.starts_with('\\') {
            return None;
        }
        let bytes = relative.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return None;
        }

        let mut combined = String::with_capacity(root.len() + relative.len() + 1);
        combined.push_str(&root);
        if !combined.ends_with('\\') {
            combined.push('\\');
        }
        combined.push_str(&relative);
        let normalized = Self::normalize_path(&combined)?;
        if is_within_normalized(&root, &normalized) {
            Some(normalized)
        } else {
            None
        }
    }

    /// 当候选路径位于根内时，返回使用 `/` 分隔的相对路径；根自身返回空字符串。
    pub fn to_relative(root_path: &str, candidate_path: &str) -> Option<String> {
        let root = Self::normalize_path(root_path)?;
        let candidate = Self::normalize_path(candidate_path)?;
        if !is_within_normalized(&root, &candidate) {
            return None;
        }

        let root_parts = path_parts(&root);
        let candidate_parts = path_parts(&candidate);
        if root_parts.len() > candidate_parts.len() {
            return None;
        }
        for (root_part, candidate_part) in root_parts.iter().zip(candidate_parts.iter()) {
            if root_part.to_lowercase() != candidate_part.to_lowercase() {
                return None;
            }
        }
        Some(candidate_parts[root_parts.len()..].join("/"))
    }
}

fn normalize_drive_or_unc(path: &str) -> Option<String> {
    if path.starts_with(r"\\") {
        return normalize_unc(path);
    }

    let bytes = path.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return None;
    }

    let drive = path.as_bytes()[0] as char;
    let mut parts: Vec<&str> = Vec::new();
    for part in path[3..].split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let mut normalized = String::with_capacity(path.len());
    normalized.push(drive);
    normalized.push_str(":\\");
    normalized.push_str(&parts.join("\\"));
    Some(normalized)
}

fn normalize_unc(path: &str) -> Option<String> {
    let mut parts = path[2..].split('\\').filter(|part| !part.is_empty());
    let server = parts.next()?;
    let share = parts.next()?;
    if matches!(server, "." | "..") || matches!(share, "." | "..") {
        return None;
    }

    let mut tail: Vec<&str> = Vec::new();
    for part in parts {
        match part {
            "" | "." => {}
            ".." => {
                tail.pop();
            }
            _ => tail.push(part),
        }
    }
    let mut normalized = String::with_capacity(path.len());
    normalized.push_str(r"\\");
    normalized.push_str(server);
    normalized.push('\\');
    normalized.push_str(share);
    for part in tail {
        normalized.push('\\');
        normalized.push_str(part);
    }
    Some(normalized)
}

fn is_within_normalized(root: &str, candidate: &str) -> bool {
    let root_key = root.to_lowercase();
    let candidate_key = candidate.to_lowercase();
    if candidate_key == root_key {
        return true;
    }
    let mut prefix = root_key;
    if !prefix.ends_with('\\') {
        prefix.push('\\');
    }
    candidate_key.starts_with(&prefix)
}

fn path_parts(path: &str) -> Vec<&str> {
    path.split('\\').filter(|part| !part.is_empty()).collect()
}
