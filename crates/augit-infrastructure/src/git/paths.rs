//! 路径归一化、仓库边界校验与与 C# 一致的自然文件名排序。

use std::cmp::Ordering;
use std::path::{Component, Path, PathBuf};

/// 取得不解析符号链接的绝对路径字符串（对应 C# `Path.GetFullPath`）。
pub fn normalize_full_path(path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    let absolute = std::path::absolute(path).ok()?;
    Some(absolute.to_string_lossy().into_owned())
}

pub(crate) fn absolute_pathbuf(path: &str) -> Option<PathBuf> {
    if path.trim().is_empty() {
        return None;
    }
    std::path::absolute(path).ok()
}

fn component_key(component: &Component<'_>) -> String {
    component.as_os_str().to_string_lossy().to_lowercase()
}

/// 判断 `candidate` 是否位于 `root` 内（大小写不敏感，按规范化分量比较）。
pub fn path_is_within(root: &str, candidate: &str) -> bool {
    let (Some(root), Some(candidate)) = (absolute_pathbuf(root), absolute_pathbuf(candidate))
    else {
        return false;
    };
    let root_components: Vec<Component<'_>> = root.components().collect();
    let candidate_components: Vec<Component<'_>> = candidate.components().collect();
    if candidate_components.len() < root_components.len() {
        return false;
    }
    root_components
        .iter()
        .zip(candidate_components.iter())
        .all(|(left, right)| component_key(left) == component_key(right))
}

/// 把仓库相对路径解析为（斜杠相对路径，完整本地路径）。
///
/// 绝对路径、越界路径和无法规范化的路径返回 `None`。
pub(crate) fn normalize_relative_path(
    repository_root: &str,
    relative_path: &str,
) -> Option<(String, String)> {
    if relative_path.trim().is_empty() || is_fully_qualified(relative_path) {
        return None;
    }
    let root = absolute_pathbuf(repository_root)?;
    let native_relative = relative_path.replace('/', std::path::MAIN_SEPARATOR_STR);
    let candidate = std::path::absolute(root.join(native_relative)).ok()?;
    let root_components: Vec<Component<'_>> = root.components().collect();
    let candidate_components: Vec<Component<'_>> = candidate.components().collect();
    if candidate_components.len() <= root_components.len() {
        return None;
    }
    if !root_components
        .iter()
        .zip(candidate_components.iter())
        .all(|(left, right)| component_key(left) == component_key(right))
    {
        return None;
    }
    let normalized_parts: Vec<String> = candidate_components[root_components.len()..]
        .iter()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    if normalized_parts.is_empty() {
        return None;
    }
    Some((
        normalized_parts.join("/"),
        candidate.to_string_lossy().into_owned(),
    ))
}

fn is_fully_qualified(path: &str) -> bool {
    if path.starts_with('/') || path.starts_with('\\') {
        return true;
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    Path::new(path).is_absolute()
}

/// 规范化完整路径并比较（去除末尾分隔符、大小写不敏感）。
pub fn paths_equal(left: &str, right: &str) -> bool {
    let (Some(left), Some(right)) = (absolute_pathbuf(left), absolute_pathbuf(right)) else {
        return false;
    };
    // Git 与 Windows API 通常返回账户长路径（如 runneradmin），而临时目录参数可能仍是
    // 8.3 短名（如 RUNNER~1）。两侧都存在时先解析为同一真实路径再比较，避免把同一个
    // 工作树误判为未登记；任一侧不存在时退回词法比较，保留对失效 Worktree 的判断能力。
    let (left, right) = match (std::fs::canonicalize(&left), std::fs::canonicalize(&right)) {
        (Ok(left), Ok(right)) => (left, right),
        _ => (left, right),
    };
    let left = left.to_string_lossy();
    let right = right.to_string_lossy();
    let left = left.trim_end_matches(['/', '\\']).to_lowercase();
    let right = right.trim_end_matches(['/', '\\']).to_lowercase();
    left == right
}

/// 自然文件名排序：数字段按数值与位数比较，文本段忽略大小写，最后按完整路径破平。
pub fn natural_name_compare(left: &str, right: &str) -> Ordering {
    if left == right {
        return Ordering::Equal;
    }
    let left_chars: Vec<char> = left.chars().collect();
    let right_chars: Vec<char> = right.chars().collect();
    let mut left_index = 0usize;
    let mut right_index = 0usize;
    while left_index < left_chars.len() && right_index < right_chars.len() {
        if left_chars[left_index].is_ascii_digit() && right_chars[right_index].is_ascii_digit() {
            let left_start = left_index;
            let right_start = right_index;
            while left_index < left_chars.len() && left_chars[left_index].is_ascii_digit() {
                left_index += 1;
            }
            while right_index < right_chars.len() && right_chars[right_index].is_ascii_digit() {
                right_index += 1;
            }
            let left_number: String = left_chars[left_start..left_index]
                .iter()
                .skip_while(|c| **c == '0')
                .collect();
            let right_number: String = right_chars[right_start..right_index]
                .iter()
                .skip_while(|c| **c == '0')
                .collect();
            match left_number.len().cmp(&right_number.len()) {
                Ordering::Equal => {}
                other => return other,
            }
            match left_number.cmp(&right_number) {
                Ordering::Equal => {}
                other => return other,
            }
            match (left_index - left_start).cmp(&(right_index - right_start)) {
                Ordering::Equal => {}
                other => return other,
            }
            continue;
        }
        let left_run = text_run_length(&left_chars, left_index);
        let right_run = text_run_length(&right_chars, right_index);
        let left_text: String = left_chars[left_index..left_index + left_run]
            .iter()
            .flat_map(|c| c.to_lowercase())
            .collect();
        let right_text: String = right_chars[right_index..right_index + right_run]
            .iter()
            .flat_map(|c| c.to_lowercase())
            .collect();
        match left_text.cmp(&right_text) {
            Ordering::Equal => {
                left_index += left_run;
                right_index += right_run;
            }
            other => {
                // 与 C# 一样，文本段不同即返回该段比较结果。
                return other;
            }
        }
    }
    let remaining = (left_chars.len() - left_index).cmp(&(right_chars.len() - right_index));
    if remaining != Ordering::Equal {
        return remaining;
    }
    left.cmp(right)
}

fn text_run_length(chars: &[char], start: usize) -> usize {
    let mut index = start;
    while index < chars.len() && !chars[index].is_ascii_digit() {
        index += 1;
    }
    index - start
}
