//! 统一差异补丁解析与双栏配对。

use super::diff::{GitDiffLine, GitDiffLineKind, GitSideBySideRow, GitTextSpan};
use super::word_diff::find_word_changes;

/// 把统一差异补丁解析为带两侧行号的结构化行。
pub fn parse_unified_diff(unified_patch: &str) -> Vec<GitDiffLine> {
    let mut lines = Vec::new();
    let mut old_line = 0i32;
    let mut new_line = 0i32;
    let mut inside_hunk = false;
    for raw_line in unified_patch.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some((next_old, next_new)) = parse_hunk_header(line) {
            old_line = next_old;
            new_line = next_new;
            inside_hunk = true;
            lines.push(GitDiffLine {
                kind: GitDiffLineKind::HunkHeader,
                old_line_number: None,
                new_line_number: None,
                text: line.to_owned(),
            });
            continue;
        }
        if !inside_hunk {
            if !line.is_empty() {
                lines.push(GitDiffLine {
                    kind: GitDiffLineKind::Metadata,
                    old_line_number: None,
                    new_line_number: None,
                    text: line.to_owned(),
                });
            }
            continue;
        }
        if line.starts_with('\\') {
            lines.push(GitDiffLine {
                kind: GitDiffLineKind::NoNewlineMarker,
                old_line_number: None,
                new_line_number: None,
                text: line.to_owned(),
            });
        } else if let Some(rest) = line.strip_prefix('-') {
            lines.push(GitDiffLine {
                kind: GitDiffLineKind::Removed,
                old_line_number: Some(old_line),
                new_line_number: None,
                text: rest.to_owned(),
            });
            old_line += 1;
        } else if let Some(rest) = line.strip_prefix('+') {
            lines.push(GitDiffLine {
                kind: GitDiffLineKind::Added,
                old_line_number: None,
                new_line_number: Some(new_line),
                text: rest.to_owned(),
            });
            new_line += 1;
        } else if let Some(rest) = line.strip_prefix(' ') {
            lines.push(GitDiffLine {
                kind: GitDiffLineKind::Context,
                old_line_number: Some(old_line),
                new_line_number: Some(new_line),
                text: rest.to_owned(),
            });
            old_line += 1;
            new_line += 1;
        } else if !line.is_empty() {
            lines.push(GitDiffLine {
                kind: GitDiffLineKind::Metadata,
                old_line_number: None,
                new_line_number: None,
                text: line.to_owned(),
            });
        }
    }
    lines
}

/// 解析 `@@ -old[,n] +new[,n] @@...` 的起始行号。
fn parse_hunk_header(line: &str) -> Option<(i32, i32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (old_text, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix('+')?;
    let (new_text, rest) = rest.split_once(" @@")?;
    let _ = rest;
    if !valid_hunk_side(old_text) || !valid_hunk_side(new_text) {
        return None;
    }
    let old_start = old_text
        .split_once(',')
        .map_or(old_text, |(start, _)| start);
    let new_start = new_text
        .split_once(',')
        .map_or(new_text, |(start, _)| start);
    Some((old_start.parse().ok()?, new_start.parse().ok()?))
}

fn valid_hunk_side(text: &str) -> bool {
    let (start, count) = match text.split_once(',') {
        Some((start, count)) => (start, Some(count)),
        None => (text, None),
    };
    !start.is_empty()
        && start.bytes().all(|byte| byte.is_ascii_digit())
        && count.is_none_or(|value| {
            !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// 把解析后的统一差异行转换为单栏/双栏 Diff 通用行。
pub fn to_side_by_side(lines: &[GitDiffLine]) -> Vec<GitSideBySideRow> {
    let mut rows = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let line = &lines[index];
        if line.kind == GitDiffLineKind::Removed {
            let mut removed = Vec::new();
            while index < lines.len() && lines[index].kind == GitDiffLineKind::Removed {
                removed.push(&lines[index]);
                index += 1;
            }
            let mut added = Vec::new();
            while index < lines.len() && lines[index].kind == GitDiffLineKind::Added {
                added.push(&lines[index]);
                index += 1;
            }
            append_changed_rows(&mut rows, &removed, &added);
            continue;
        }
        if line.kind == GitDiffLineKind::Added {
            append_changed_rows(&mut rows, &[], std::slice::from_ref(&line));
            index += 1;
            continue;
        }
        rows.push(GitSideBySideRow {
            old_line_number: line.old_line_number,
            old_text: Some(line.text.clone()),
            old_changes: Vec::new(),
            new_line_number: line.new_line_number,
            new_text: Some(line.text.clone()),
            new_changes: Vec::new(),
            kind: line.kind,
        });
        index += 1;
    }
    rows
}

fn append_changed_rows(
    rows: &mut Vec<GitSideBySideRow>,
    removed: &[&GitDiffLine],
    added: &[&GitDiffLine],
) {
    let count = removed.len().max(added.len());
    for index in 0..count {
        let old_line = removed.get(index).copied();
        let new_line = added.get(index).copied();
        let (old_changes, new_changes): (Vec<GitTextSpan>, Vec<GitTextSpan>) =
            match (old_line, new_line) {
                (Some(old), Some(new)) => find_word_changes(&old.text, &new.text),
                (None, Some(new)) => (
                    Vec::new(),
                    vec![GitTextSpan::new(0, new.text.encode_utf16().count() as i32)],
                ),
                (Some(old), None) => (
                    vec![GitTextSpan::new(0, old.text.encode_utf16().count() as i32)],
                    Vec::new(),
                ),
                (None, None) => (Vec::new(), Vec::new()),
            };
        let kind = if old_line.is_none() {
            GitDiffLineKind::Added
        } else if new_line.is_none() {
            GitDiffLineKind::Removed
        } else {
            GitDiffLineKind::Modified
        };
        rows.push(GitSideBySideRow {
            old_line_number: old_line.and_then(|line| line.old_line_number),
            old_text: old_line.map(|line| line.text.clone()),
            old_changes,
            new_line_number: new_line.and_then(|line| line.new_line_number),
            new_text: new_line.map(|line| line.text.clone()),
            new_changes,
            kind,
        });
    }
}
