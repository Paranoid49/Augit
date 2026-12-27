//! Git 核心纯规则契约测试（版本、提交信息、Diff 解析/导航与文件选择）。

use augit_core::git::{
    find_word_changes, get_change_start_lines, parse_unified_diff, to_side_by_side,
    validate_conventional_commit, GitChangeGroup, GitChangeKind, GitChangedFile, GitDiffLineKind,
    GitFileSelection, GitTextSpan, GitVersion,
};

const PATCH: &str = "diff --git a/file.txt b/file.txt\n--- a/file.txt\n+++ b/file.txt\n@@ -1,2 +1,2 @@\n same\n-old value\n+new value\n";

#[test]
fn git_version_parses_release_suffixes_and_rejects_invalid_output() {
    assert_eq!(
        GitVersion::try_parse("git version 2.40.0"),
        Some(GitVersion::new(2, 40, 0))
    );
    assert_eq!(
        GitVersion::try_parse("git version 2.45.1.windows.1"),
        Some(GitVersion::new(2, 45, 1))
    );
    assert_eq!(
        GitVersion::try_parse("GIT VERSION 3.0.12.preview"),
        Some(GitVersion::new(3, 0, 12))
    );
    for invalid in [
        None,
        Some(""),
        Some("2.45.1"),
        Some("git version 2.45"),
        Some("git version x.45.1"),
        Some("git version 99999999999.1.1"),
    ] {
        assert_eq!(GitVersion::try_parse(invalid.unwrap_or("")), None);
    }
    assert!(!GitVersion::new(2, 39, 9).is_supported());
    assert!(GitVersion::new(2, 40, 0).is_supported());
    assert!(GitVersion::new(2, 40, 1).is_supported());
    assert!(GitVersion::new(3, 0, 0).is_supported());
    assert_eq!(GitVersion::MINIMUM_SUPPORTED.to_string(), "2.40.0");
}

#[test]
fn git_conventional_commit_validator_covers_header_scope_breaking_and_body_rules() {
    for valid in [
        "feat: add diff view",
        "fix(parser): handle CRLF",
        "refactor!: drop legacy pipeline",
        "docs(readme)!: clarify setup\n\nBody text.\n\nBREAKING CHANGE: setup changed",
        "chore: one line\r\n\r\nBREAKING-CHANGE: old key removed",
        "build(deps): 中文标题",
        "feat(scope with space): 规范只禁止括号和换行",
    ] {
        let result = validate_conventional_commit(Some(valid));
        assert!(
            result.is_valid,
            "应有效: {valid:?} -> {:?}",
            result.error_message
        );
    }
    let empty = validate_conventional_commit(Some(" \n\t"));
    assert!(!empty.is_valid);
    assert_eq!(empty.error_message.as_deref(), Some("提交信息不能为空。"));
    let none = validate_conventional_commit(None);
    assert!(!none.is_valid);
    for invalid in [
        "feat add diff view",
        "feat(): empty scope",
        "feat!:no space",
        ": no type",
        "feat: ",
        "feat:  leading space",
        "feat(scope)(scope2): duplicate",
    ] {
        assert!(
            !validate_conventional_commit(Some(invalid)).is_valid,
            "应无效: {invalid:?}"
        );
    }
    let missing_blank = validate_conventional_commit(Some("feat: title\nbody"));
    assert!(!missing_blank.is_valid);
    assert_eq!(
        missing_blank.error_message.as_deref(),
        Some("提交正文必须与标题之间保留一个空行。")
    );
    let bad_footer =
        validate_conventional_commit(Some("feat: title\n\nBREAKING CHANGE missing colon"));
    assert!(!bad_footer.is_valid);
    assert_eq!(
        bad_footer.error_message.as_deref(),
        Some("破坏性变更 footer 必须使用 BREAKING CHANGE: description 格式。")
    );
    // 正文中普通提到 BREAKING CHANGE 的句子也会按 footer 规则检查，与 C# 行为一致。
    assert!(!validate_conventional_commit(Some("feat: title\n\nBREAKING-CHANGE: ")).is_valid);
}

#[test]
fn git_unified_diff_parser_preserves_line_numbers_and_side_by_side_word_changes() {
    let lines = parse_unified_diff(PATCH);
    let context = lines
        .iter()
        .find(|line| line.kind == GitDiffLineKind::Context)
        .unwrap();
    let removed = lines
        .iter()
        .find(|line| line.kind == GitDiffLineKind::Removed)
        .unwrap();
    let added = lines
        .iter()
        .find(|line| line.kind == GitDiffLineKind::Added)
        .unwrap();
    assert_eq!(
        (context.old_line_number, context.new_line_number),
        (Some(1), Some(1))
    );
    assert_eq!(
        (removed.old_line_number, removed.new_line_number),
        (Some(2), None)
    );
    assert_eq!(
        (added.old_line_number, added.new_line_number),
        (None, Some(2))
    );

    let rows = to_side_by_side(&lines);
    let changed = rows
        .iter()
        .find(|row| row.kind == GitDiffLineKind::Modified)
        .unwrap();
    assert_eq!(changed.old_text.as_deref(), Some("old value"));
    assert_eq!(changed.new_text.as_deref(), Some("new value"));
    assert_eq!(changed.old_changes, vec![GitTextSpan::new(0, 3)]);
    assert_eq!(changed.new_changes, vec![GitTextSpan::new(0, 3)]);

    let (old_changes, new_changes) = find_word_changes("你好世界", "你好天地");
    assert_eq!(old_changes, vec![GitTextSpan::new(2, 2)]);
    assert_eq!(new_changes, vec![GitTextSpan::new(2, 2)]);
    assert_eq!(find_word_changes("same", "same"), (vec![], vec![]));
    // 超过 256 词元时使用公共前后缀退化，仍给出连续区间。
    let old_long = vec!["word"; 300].join(" ");
    let new_long = old_long.replace("word", "WORD");
    let (old_spans, new_spans) = find_word_changes(&old_long, &new_long);
    assert!(!old_spans.is_empty());
    assert_eq!(old_spans.len(), new_spans.len());
}

#[test]
fn git_diff_parser_handles_no_newline_markers_and_hunk_only_patches() {
    let lines = parse_unified_diff("@@ -1 +1 @@\n-old\n\\ No newline at end of file\n+new\n");
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0].kind, GitDiffLineKind::HunkHeader);
    assert_eq!(lines[2].kind, GitDiffLineKind::NoNewlineMarker);
    let rows = to_side_by_side(&lines);
    // 无换行标记位于删除与新增之间时，C# 的分组逻辑不会跨越它配对两侧，
    // 而是保留一条 Removed、一条标记行与一条 Added。
    let kinds: Vec<GitDiffLineKind> = rows.iter().map(|row| row.kind).collect();
    assert_eq!(
        kinds,
        vec![
            GitDiffLineKind::HunkHeader,
            GitDiffLineKind::Removed,
            GitDiffLineKind::NoNewlineMarker,
            GitDiffLineKind::Added
        ]
    );
    let removed = rows
        .iter()
        .find(|row| row.kind == GitDiffLineKind::Removed)
        .unwrap();
    assert_eq!(
        removed.old_changes,
        vec![GitTextSpan::new(0, "old".encode_utf16().count() as i32)]
    );
}

#[test]
fn git_diff_navigation_groups_contiguous_changes_and_ignores_metadata() {
    let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,4 +1,5 @@\n 上文\n-旧甲\n-旧乙\n+新甲\n+新乙\n+新丙\n 中间未变\n-末尾旧值\n+末尾新值\n";
    let lines = parse_unified_diff(patch);
    let kinds: Vec<GitDiffLineKind> = lines.iter().map(|line| line.kind).collect();
    assert_eq!(get_change_start_lines(kinds), vec![2, 8]);
    let side = to_side_by_side(&lines);
    let side_kinds: Vec<GitDiffLineKind> = side.iter().map(|row| row.kind).collect();
    assert_eq!(get_change_start_lines(side_kinds), vec![2, 6]);

    let kinds = vec![
        GitDiffLineKind::HunkHeader,
        GitDiffLineKind::Removed,
        GitDiffLineKind::NoNewlineMarker,
        GitDiffLineKind::Added,
        GitDiffLineKind::NoNewlineMarker,
    ];
    assert_eq!(get_change_start_lines(kinds), vec![1]);
    let kinds = vec![
        GitDiffLineKind::Added,
        GitDiffLineKind::Added,
        GitDiffLineKind::Context,
        GitDiffLineKind::Removed,
        GitDiffLineKind::Removed,
        GitDiffLineKind::Context,
        GitDiffLineKind::Modified,
    ];
    assert_eq!(get_change_start_lines(kinds), vec![1, 4, 7]);
    assert!(get_change_start_lines(vec![]).is_empty());
    assert!(
        get_change_start_lines(vec![GitDiffLineKind::Metadata, GitDiffLineKind::Context])
            .is_empty()
    );
}

fn changed_file(path: &str, group: GitChangeGroup, kind: GitChangeKind) -> GitChangedFile {
    GitChangedFile::new(path, None, group, kind, true, false)
}

#[test]
fn git_file_selection_auto_selects_tracked_and_preserves_user_choice() {
    let mut selection = GitFileSelection::new();
    let tracked = changed_file(
        "tracked.txt",
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
    );
    let untracked = changed_file(
        "new.txt",
        GitChangeGroup::UnversionedFiles,
        GitChangeKind::Untracked,
    );
    selection.reconcile([&tracked, &untracked]);
    assert!(selection.is_selected("tracked.txt"));
    assert!(!selection.is_selected("new.txt"));

    selection.set_selected("tracked.txt", false);
    let changed_again = GitChangedFile {
        has_working_tree_changes: true,
        ..tracked.clone()
    };
    selection.reconcile([&changed_again]);
    assert!(!selection.is_selected("tracked.txt"));

    selection.set_selected("removed.txt", true);
    let remaining = changed_file(
        "remaining.txt",
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
    );
    selection.reconcile([&remaining]);
    assert!(!selection.is_selected("removed.txt"));
    assert!(selection.is_selected("remaining.txt"));

    let first = changed_file(
        "first.txt",
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
    );
    let second = changed_file(
        "second.txt",
        GitChangeGroup::Changes,
        GitChangeKind::Modified,
    );
    selection.set_selected("outside.txt", true);
    selection.set_group_selected([&first, &second], true);
    selection.set_group_selected([&first], false);
    assert!(!selection.is_selected("first.txt"));
    assert!(selection.is_selected("second.txt"));
    assert!(selection.is_selected("outside.txt"));
    // 大小写不敏感：Windows 路径语义与 C# HashSet OrdinalIgnoreCase 一致。
    assert!(selection.is_selected("SECOND.TXT"));
}
