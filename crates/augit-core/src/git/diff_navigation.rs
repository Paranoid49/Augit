//! 差异正文中变更块的导航定位。

use super::diff::GitDiffLineKind;

/// 返回每次连续变更在正文（去除元数据和补丁段头）中的一基起始行号。
///
/// 无换行标记不占正文行，也不会把同一次替换拆成两处。
pub fn get_change_start_lines<I>(line_kinds: I) -> Vec<i32>
where
    I: IntoIterator<Item = GitDiffLineKind>,
{
    let mut starts = Vec::new();
    let mut visible_line = 0i32;
    let mut inside_change = false;
    for kind in line_kinds {
        if kind == GitDiffLineKind::NoNewlineMarker {
            continue;
        }
        if matches!(
            kind,
            GitDiffLineKind::Metadata | GitDiffLineKind::HunkHeader
        ) {
            inside_change = false;
            continue;
        }
        visible_line += 1;
        let changed = matches!(
            kind,
            GitDiffLineKind::Added | GitDiffLineKind::Removed | GitDiffLineKind::Modified
        );
        if changed && !inside_change {
            starts.push(visible_line);
        }
        inside_change = changed;
    }
    starts
}
