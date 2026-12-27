//! Stash/Reset/Rollback、Worktree 安全移除与 Merge/Rebase/Smart Checkout 会话测试。

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use augit_core::git::{
    GitAdvancedOperationKind, GitChangeKind, GitDiffContentStatus, GitOperationAction,
    GitOperationFailureKind, GitOperationKind, GitOperationRequest, GitRepositoryKind,
    GitRepositorySnapshot, GitResetMode, GitRuntimeInfo, GitStatusSnapshot,
};
use augit_infrastructure::git::{
    parse_conflict_index, parse_stash_subject, GitCommandMode, GitCommandRunner,
    GitExecutableLocator, GitOperationService, GitRepositoryService, GitStatusService,
    GitTerminalSessions, GitWorkspaceStateService, GitWorktreeService, NoCancellation,
    RecycleBinResult,
};
use tempfile::TempDir;

fn runtime() -> GitRuntimeInfo {
    let runtime = GitExecutableLocator::new().resolve(None, &NoCancellation);
    assert!(runtime.is_available(), "{:?}", runtime.unavailable_reason);
    runtime
}

fn executable() -> String {
    runtime().executable().unwrap().to_owned()
}

fn run_git(root: &Path, arguments: &[&str]) -> augit_infrastructure::git::GitCommandResult {
    GitCommandRunner::new().run(
        &executable(),
        &root.to_string_lossy(),
        arguments,
        GitCommandMode::LocalWrite,
        &NoCancellation,
    )
}

fn git_ok(root: &Path, arguments: &[&str]) -> String {
    let result = run_git(root, arguments);
    assert!(
        result.is_success(),
        "git {:?} 失败: {}",
        arguments,
        result.error_message
    );
    result.standard_output
}

struct Repo {
    _directory: TempDir,
    root: String,
    runtime: GitRuntimeInfo,
    snapshot: GitRepositorySnapshot,
}

fn new_repo() -> Repo {
    let directory = tempfile::tempdir().unwrap();
    let runtime = runtime();
    let root = directory.path().to_string_lossy().into_owned();
    let initialized = GitRepositoryService::new(runtime.clone())
        .unwrap()
        .initialize(&root, &NoCancellation);
    assert!(initialized.is_success, "{:?}", initialized.error_message);
    let path = Path::new(&root);
    git_ok(path, &["config", "user.name", "Augit Tests"]);
    git_ok(
        path,
        &["config", "user.email", "augit-tests@example.invalid"],
    );
    Repo {
        _directory: directory,
        root,
        runtime,
        snapshot: initialized.repository.unwrap(),
    }
}

fn write_file(root: &Path, relative_path: &str, content: &str) {
    let path = root.join(relative_path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn read_text(root: &Path, relative_path: &str) -> String {
    fs::read_to_string(root.join(relative_path))
        .unwrap()
        .replace("\r\n", "\n")
}

fn commit_file(root: &Path, relative_path: &str, content: &str, message: &str) -> String {
    write_file(root, relative_path, content);
    git_ok(root, &["add", "--", relative_path]);
    git_ok(root, &["commit", "-m", message]);
    git_ok(root, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn head(root: &Path) -> String {
    git_ok(root, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn status(repo: &Repo) -> GitStatusSnapshot {
    GitStatusService::new(repo.runtime.clone())
        .unwrap()
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap()
}

fn workspace_service(
    runtime: &GitRuntimeInfo,
    recycled: Arc<Mutex<Vec<String>>>,
) -> GitWorkspaceStateService {
    let mover = move |path: &str| {
        recycled.lock().unwrap().push(path.to_owned());
        let path_ref = Path::new(path);
        if path_ref.is_dir() {
            let _ = fs::remove_dir_all(path_ref);
        } else if path_ref.is_file() {
            let _ = fs::remove_file(path_ref);
        }
        RecycleBinResult::success()
    };
    GitWorkspaceStateService::with_components(
        runtime.clone(),
        GitCommandRunner::with_limits(Duration::from_secs(30), 8 * 1024 * 1024),
        GitCommandRunner::with_limits(Duration::from_secs(30), 20 * 1024 * 1024),
        GitStatusService::new(runtime.clone()).unwrap(),
        Arc::new(mover),
    )
    .unwrap()
}

#[test]
fn git_workspace_parses_stash_subjects_and_conflict_index() {
    assert_eq!(
        parse_stash_subject("WIP on feature/foo: abc123 my work"),
        ("feature/foo".to_owned(), "abc123 my work".to_owned())
    );
    assert_eq!(
        parse_stash_subject("On main: saved changes"),
        ("main".to_owned(), "saved changes".to_owned())
    );
    assert_eq!(
        parse_stash_subject("On : no branch"),
        (String::new(), "On : no branch".to_owned())
    );
    assert_eq!(
        parse_stash_subject("No known prefix: payload"),
        (String::new(), "No known prefix: payload".to_owned())
    );
    assert_eq!(
        parse_stash_subject("On truncated: "),
        ("truncated".to_owned(), "On truncated: ".to_owned())
    );

    let entries = parse_conflict_index(
        "100644 aaaa 1\tconflict.txt\0100644 bbbb 2\tconflict.txt\0100755 cccc 3\tconflict.txt\0100644 dddd 2\tdir/added.txt\0",
    )
    .unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].relative_path, "conflict.txt");
    assert_eq!(entries[0].ancestor_object.as_deref(), Some("aaaa"));
    assert_eq!(entries[0].theirs_mode.as_deref(), Some("100755"));
    assert!(entries[0].uses_only_regular_files());
    assert!(entries[0].to_info().has_theirs);
    assert!(entries[1].ancestor_object.is_none());
    assert!(entries[1].yours_object.is_some());
    assert!(!entries[1].theirs_object.is_some());
    assert!(parse_conflict_index("bad record\0").is_none());
    assert!(parse_conflict_index("100644 a 4\tfile\0").is_none());
    assert!(parse_conflict_index("100644 a 1\tfile\0100644 b 1\tfile\0").is_none());
}

#[test]
fn git_workspace_stash_roundtrip_files_content_keep_index_and_limits() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    commit_file(root, "tracked.txt", "base\n", "test: base");
    commit_file(root, "second.txt", "base second\n", "test: second base");
    write_file(root, "tracked.txt", "staged\n");
    git_ok(root, &["add", "--", "tracked.txt"]);
    write_file(root, "tracked.txt", "working\n");
    write_file(root, "untracked.txt", "loose\n");
    let recycled = Arc::new(Mutex::new(Vec::new()));
    let service = workspace_service(&repo.runtime, recycled.clone());
    let stashed = service.stash_with_options(
        &repo.snapshot,
        Some("my work"),
        true,
        false,
        &NoCancellation,
    );
    assert!(stashed.is_success, "{:?}", stashed.error_message);
    assert!(stashed.actual_status.unwrap().files.is_empty());
    let stashes = service.read_stashes(&repo.snapshot, &NoCancellation);
    assert!(stashes.is_success, "{:?}", stashes.error_message);
    let stashes = stashes.stashes.unwrap();
    assert_eq!(stashes.len(), 1);
    assert_eq!(stashes[0].reference, "stash@{0}");
    assert_eq!(stashes[0].branch, main_branch);
    assert_eq!(stashes[0].message, "my work");
    assert!(stashes[0].subject.contains("my work"));
    assert!(!stashes[0].parent_hash.is_empty());
    assert!(chrono::DateTime::parse_from_rfc3339(&stashes[0].date).is_ok());

    let files = service.read_stash_files(&repo.snapshot, "stash@{0}", &NoCancellation);
    assert!(files.is_success, "{:?}", files.error_message);
    let files = files.files.unwrap();
    assert!(files.iter().any(|file| file.path == "tracked.txt"));
    assert!(files.iter().any(|file| file.path == "untracked.txt"));
    assert!(files.iter().all(|file| !file.status.is_empty()));
    let content = service.read_stash_content(&repo.snapshot, "stash@{0}", &NoCancellation);
    assert!(content.is_success, "{:?}", content.error_message);
    let document = content.document.unwrap();
    assert_eq!(document.status, GitDiffContentStatus::Ready);
    assert!(document.unified_patch.unwrap().contains("working"));
    for invalid in ["stash@{x}", "HEAD", "--index", ""] {
        let invalid_read = service.read_stash_content(&repo.snapshot, invalid, &NoCancellation);
        assert_eq!(
            invalid_read.failure_kind,
            GitOperationFailureKind::InvalidRequest
        );
        assert_eq!(
            invalid_read.error_message.as_deref(),
            Some("Stash 引用无效。")
        );
        let invalid_files = service.read_stash_files(&repo.snapshot, invalid, &NoCancellation);
        assert_eq!(
            invalid_files.failure_kind,
            GitOperationFailureKind::InvalidRequest
        );
        let invalid_apply = service.unstash(&repo.snapshot, invalid, true, &NoCancellation);
        assert_eq!(
            invalid_apply.failure_kind,
            GitOperationFailureKind::InvalidRequest
        );
        let invalid_delete = service.delete_stash(&repo.snapshot, invalid, &NoCancellation);
        assert_eq!(
            invalid_delete.failure_kind,
            GitOperationFailureKind::InvalidRequest
        );
    }
    // apply 保留 stash，随后清理工作区并 pop 删除 stash。
    let applied = service.unstash(&repo.snapshot, "stash@{0}", true, &NoCancellation);
    assert!(applied.is_success, "{:?}", applied.error_message);
    assert_eq!(read_text(root, "tracked.txt"), "working\n");
    assert_eq!(read_text(root, "untracked.txt"), "loose\n");
    assert_eq!(
        service
            .read_stashes(&repo.snapshot, &NoCancellation)
            .stashes
            .unwrap()
            .len(),
        1
    );
    git_ok(root, &["reset", "--hard", "HEAD"]);
    git_ok(root, &["clean", "-fd"]);
    let popped = service.unstash(&repo.snapshot, "stash@{0}", false, &NoCancellation);
    assert!(popped.is_success, "{:?}", popped.error_message);
    assert_eq!(read_text(root, "tracked.txt"), "working\n");
    assert_eq!(read_text(root, "untracked.txt"), "loose\n");
    assert!(service
        .read_stashes(&repo.snapshot, &NoCancellation)
        .stashes
        .unwrap()
        .is_empty());

    // keep-index：已暂存改动留在工作区/索引，未暂存内容进入 stash。
    git_ok(root, &["reset", "--hard", "HEAD"]);
    git_ok(root, &["clean", "-fd"]);
    write_file(root, "tracked.txt", "staged keep\n");
    git_ok(root, &["add", "--", "tracked.txt"]);
    write_file(root, "second.txt", "unstaged stash\n");
    let kept = service.stash_with_options(&repo.snapshot, None, false, true, &NoCancellation);
    assert!(kept.is_success, "{:?}", kept.error_message);
    assert_eq!(read_text(root, "tracked.txt"), "staged keep\n");
    assert_eq!(read_text(root, "second.txt"), "base second\n");
    let kept_status = status(&repo);
    let tracked = kept_status
        .files
        .iter()
        .find(|f| f.relative_path == "tracked.txt")
        .unwrap();
    assert!(tracked.has_staged_changes);
    assert!(!tracked.has_working_tree_changes);
    let stashes = service
        .read_stashes(&repo.snapshot, &NoCancellation)
        .stashes
        .unwrap();
    assert_eq!(stashes.len(), 1);
    assert!(
        service
            .delete_stash(&repo.snapshot, "stash@{0}", &NoCancellation)
            .is_success
    );
    assert!(service
        .read_stashes(&repo.snapshot, &NoCancellation)
        .stashes
        .unwrap()
        .is_empty());

    // 超限内容只返回摘要；列表超限返回稳定错误。
    write_file(root, "tracked.txt", &"超限内容".repeat(200));
    assert!(
        service
            .stash(&repo.snapshot, None, false, &NoCancellation)
            .is_success
    );
    let capped = GitWorkspaceStateService::with_components(
        repo.runtime.clone(),
        GitCommandRunner::with_limits(Duration::from_secs(30), 16),
        GitCommandRunner::with_limits(Duration::from_secs(30), 128),
        GitStatusService::new(repo.runtime.clone()).unwrap(),
        Arc::new(|_: &str| RecycleBinResult::success()),
    )
    .unwrap();
    let oversized = capped.read_stash_content(&repo.snapshot, "stash@{0}", &NoCancellation);
    assert!(oversized.is_success, "{:?}", oversized.error_message);
    let doc = oversized.document.unwrap();
    assert_eq!(doc.status, GitDiffContentStatus::OutputTooLarge);
    assert!(doc.unified_patch.is_none());
    let list_truncated = capped.read_stashes(&repo.snapshot, &NoCancellation);
    assert!(!list_truncated.is_success);
    assert!(list_truncated.error_message.unwrap().contains("8 MB"));
}

#[test]
fn git_workspace_reset_modes_invalid_targets_and_cancellation() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let first = commit_file(root, "value.txt", "one\n", "test: one");
    let second = commit_file(root, "value.txt", "two\n", "test: two");
    let _third = commit_file(root, "value.txt", "three\n", "test: three");
    let recycled = Arc::new(Mutex::new(Vec::new()));
    let service = workspace_service(&repo.runtime, recycled);

    let soft = service.reset(&repo.snapshot, &second, GitResetMode::Soft, &NoCancellation);
    assert!(soft.is_success, "{:?}", soft.error_message);
    assert_eq!(head(root), second);
    assert_eq!(read_text(root, "value.txt"), "three\n");
    let soft_status = soft.actual_status.unwrap();
    let file = soft_status
        .files
        .iter()
        .find(|f| f.relative_path == "value.txt")
        .unwrap();
    assert!(file.has_staged_changes);
    assert!(!file.has_working_tree_changes);

    let mixed = service.reset(
        &repo.snapshot,
        &second,
        GitResetMode::Mixed,
        &NoCancellation,
    );
    assert!(mixed.is_success, "{:?}", mixed.error_message);
    assert_eq!(head(root), second);
    let mixed_file = mixed.actual_status.unwrap().files[0].clone();
    assert!(!mixed_file.has_staged_changes);
    assert!(mixed_file.has_working_tree_changes);

    let hard = service.reset(&repo.snapshot, &first, GitResetMode::Hard, &NoCancellation);
    assert!(hard.is_success, "{:?}", hard.error_message);
    assert_eq!(head(root), first);
    assert_eq!(read_text(root, "value.txt"), "one\n");
    assert!(hard.actual_status.unwrap().files.is_empty());

    write_file(root, "value.txt", "保留工作区\n");
    let before_invalid = head(root);
    for revision in ["", "--hard", "HEAD\n--hard", "refs/heads/does-not-exist"] {
        let result = service.reset(
            &repo.snapshot,
            revision,
            GitResetMode::Hard,
            &NoCancellation,
        );
        assert!(!result.is_success);
        assert_eq!(result.failure_kind, GitOperationFailureKind::InvalidRequest);
        assert_eq!(read_text(root, "value.txt"), "保留工作区\n");
        assert_eq!(head(root), before_invalid);
    }

    let index_before = fs::read(root.join(".git").join("index")).unwrap();
    let token = augit_infrastructure::git::GitCancelToken::new();
    token.cancel();
    let cancelled = service.reset(&repo.snapshot, &second, GitResetMode::Hard, &token);
    assert_eq!(cancelled.failure_kind, GitOperationFailureKind::Cancelled);
    assert_eq!(cancelled.error_message.as_deref(), Some("Git 操作已取消。"));
    let cancelled_status = cancelled.actual_status.unwrap();
    assert_eq!(cancelled_status.files.len(), 1);
    assert_eq!(cancelled_status.files[0].relative_path, "value.txt");
    assert!(cancelled_status.files[0].has_working_tree_changes);
    assert!(!cancelled_status.files[0].has_staged_changes);
    assert_eq!(head(root), before_invalid);
    assert_eq!(read_text(root, "value.txt"), "保留工作区\n");
    assert_eq!(
        fs::read(root.join(".git").join("index")).unwrap(),
        index_before
    );

    let mut broken_runtime = repo.runtime.clone();
    broken_runtime.executable_path = Some(
        repo._directory
            .path()
            .join("missing-git.exe")
            .to_string_lossy()
            .into_owned(),
    );
    let broken = GitWorkspaceStateService::with_components(
        broken_runtime,
        GitCommandRunner::new(),
        GitCommandRunner::new(),
        GitStatusService::new(repo.runtime.clone()).unwrap(),
        Arc::new(|_: &str| panic!("Reset 不得调用回收站")),
    )
    .unwrap();
    let failed_start = broken.reset(&repo.snapshot, "HEAD", GitResetMode::Hard, &NoCancellation);
    assert!(!failed_start.is_success);
    assert_eq!(
        failed_start.failure_kind,
        GitOperationFailureKind::CommandFailed
    );
    assert!(failed_start.error_message.unwrap().contains("无法启动 Git"));
    assert_eq!(read_text(root, "value.txt"), "保留工作区\n");
}

#[test]
fn git_workspace_rollback_restores_renames_recycles_added_and_handles_failure() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    commit_file(root, "tracked.txt", "base\n", "test: base");
    commit_file(root, "recreated.txt", "base\n", "test: recreated base");
    let recycled = Arc::new(Mutex::new(Vec::new()));
    let service = workspace_service(&repo.runtime, recycled.clone());

    // 多文件未勾选删除：追踪改动恢复，暂存新增仅取消暂存，未跟踪保留。
    write_file(root, "tracked.txt", "changed\n");
    write_file(root, "untracked.txt", "untracked\n");
    write_file(root, "added.txt", "added\n");
    git_ok(root, &["add", "--", "added.txt"]);
    let before = status(&repo);
    let result = service.rollback_many(&repo.snapshot, &before.files, false, &NoCancellation);
    assert!(result.is_success, "{:?}", result.error_message);
    assert_eq!(read_text(root, "tracked.txt"), "base\n");
    assert_eq!(read_text(root, "untracked.txt"), "untracked\n");
    assert_eq!(read_text(root, "added.txt"), "added\n");
    assert!(recycled.lock().unwrap().is_empty());
    let remaining: Vec<String> = status(&repo)
        .files
        .into_iter()
        .map(|f| f.relative_path)
        .collect();
    assert_eq!(remaining.len(), 2);
    assert!(remaining.contains(&"untracked.txt".to_owned()));
    assert!(remaining.contains(&"added.txt".to_owned()));
    assert_eq!(
        status(&repo)
            .files
            .iter()
            .find(|f| f.relative_path == "added.txt")
            .unwrap()
            .kind,
        GitChangeKind::Untracked
    );

    // 勾选删除：新增与未跟踪进入回收站并被移除。
    write_file(root, "added2.txt", "added2\n");
    git_ok(root, &["add", "--", "added2.txt"]);
    let before = status(&repo);
    let deleted = service.rollback_many(&repo.snapshot, &before.files, true, &NoCancellation);
    assert!(deleted.is_success, "{:?}", deleted.error_message);
    assert!(!root.join("untracked.txt").exists());
    assert!(!root.join("added.txt").exists());
    assert!(!root.join("added2.txt").exists());
    assert_eq!(recycled.lock().unwrap().len(), 3);
    assert!(status(&repo).files.is_empty());

    // 复合状态“暂存删除 + 同路径未跟踪重建”：必须先回收工作区副本，再恢复 HEAD。
    git_ok(root, &["rm", "--cached", "--", "recreated.txt"]);
    write_file(root, "recreated.txt", "recreated\n");
    let composite = status(&repo);
    assert_eq!(composite.files.len(), 1);
    let recycled_single = Arc::new(Mutex::new(Vec::new()));
    let single_service = workspace_service(&repo.runtime, recycled_single.clone());
    let restored = single_service.rollback(&repo.snapshot, &composite.files[0], &NoCancellation);
    assert!(restored.is_success, "{:?}", restored.error_message);
    assert_eq!(recycled_single.lock().unwrap().len(), 1);
    assert_eq!(read_text(root, "recreated.txt"), "base\n");
    assert!(status(&repo).files.is_empty());

    // 回收失败时不得先恢复 HEAD，也不得删除工作区文件。
    git_ok(root, &["rm", "--cached", "--", "recreated.txt"]);
    write_file(root, "recreated.txt", "recreated\n");
    let composite = status(&repo);
    let failed_service = GitWorkspaceStateService::with_components(
        repo.runtime.clone(),
        GitCommandRunner::new(),
        GitCommandRunner::new(),
        GitStatusService::new(repo.runtime.clone()).unwrap(),
        Arc::new(|_: &str| RecycleBinResult::failure("回收站不可用")),
    )
    .unwrap();
    let failed = failed_service.rollback(&repo.snapshot, &composite.files[0], &NoCancellation);
    assert!(!failed.is_success);
    assert_eq!(failed.failure_kind, GitOperationFailureKind::CommandFailed);
    assert!(failed.error_message.unwrap().contains("回收站不可用"));
    assert_eq!(read_text(root, "recreated.txt"), "recreated\n");
    let actual = status(&repo);
    let actual_file = actual
        .files
        .iter()
        .find(|f| f.relative_path == "recreated.txt")
        .unwrap();
    assert_eq!(
        (actual_file.index_status, actual_file.work_tree_status),
        ('D', '?')
    );

    // 重命名回滚：取消暂存、回收新路径并恢复原路径。
    git_ok(root, &["reset", "--hard", "HEAD"]);
    git_ok(root, &["mv", "tracked.txt", "renamed.txt"]);
    let renamed_status = status(&repo);
    let recycled_rename = Arc::new(Mutex::new(Vec::new()));
    let rename_service = workspace_service(&repo.runtime, recycled_rename.clone());
    let rename_result =
        rename_service.rollback(&repo.snapshot, &renamed_status.files[0], &NoCancellation);
    assert!(
        rename_result.is_success,
        "{:?}",
        rename_result.error_message
    );
    assert!(root.join("tracked.txt").exists());
    assert!(!root.join("renamed.txt").exists());
    assert_eq!(recycled_rename.lock().unwrap().len(), 1);
    assert!(status(&repo).files.is_empty());

    // 冲突文件与越界路径被拒绝。
    let unmerged = augit_core::git::GitChangedFile::new(
        "conflict.txt",
        None,
        augit_core::git::GitChangeGroup::Changes,
        GitChangeKind::Unmerged,
        true,
        true,
    );
    let rejected = service.rollback(&repo.snapshot, &unmerged, &NoCancellation);
    assert_eq!(
        rejected.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    let escaped = augit_core::git::GitChangedFile::new(
        "../outside.txt",
        None,
        augit_core::git::GitChangeGroup::Changes,
        GitChangeKind::Modified,
        false,
        true,
    );
    let escaped_result = service.rollback(&repo.snapshot, &escaped, &NoCancellation);
    assert_eq!(
        escaped_result.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        escaped_result.error_message.as_deref(),
        Some("Rollback 文件路径越过了仓库边界。")
    );
    let empty = service.rollback_many(&repo.snapshot, &[], true, &NoCancellation);
    assert_eq!(empty.failure_kind, GitOperationFailureKind::InvalidRequest);
    assert_eq!(
        empty.error_message.as_deref(),
        Some("没有选择要回滚的文件。")
    );
}

fn worktree_service(repo: &Repo, sessions: &GitTerminalSessions) -> GitWorktreeService {
    GitWorktreeService::with_components(
        repo.runtime.clone(),
        GitCommandRunner::new(),
        GitStatusService::new(repo.runtime.clone()).unwrap(),
        sessions.clone(),
    )
    .unwrap()
}

#[test]
fn git_worktree_lists_creates_detects_dirty_and_safely_removes() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    commit_file(root, "readme.txt", "base\n", "test: base");
    let linked_parent = tempfile::tempdir().unwrap();
    let sessions_dir = tempfile::tempdir().unwrap();
    let sessions = GitTerminalSessions::new(sessions_dir.path());
    let service = worktree_service(&repo, &sessions);
    let linked = linked_parent.path().join("linked");
    let linked_text = linked.to_string_lossy().into_owned();

    let created = service.create(
        &repo.snapshot,
        &linked_text,
        &main_branch,
        Some("wt-branch"),
        &NoCancellation,
    );
    assert!(created.is_success, "{:?}", created.error_message);
    assert!(linked.is_dir());
    let listed = service.read(&repo.snapshot, &NoCancellation);
    assert!(listed.is_success, "{:?}", listed.error_message);
    let worktrees = listed.worktrees.unwrap();
    assert_eq!(worktrees.len(), 2);
    let primary = worktrees.iter().find(|wt| wt.is_main).unwrap();
    assert!(primary.is_current);
    assert!(paths_same(&primary.path, &repo.root));
    let linked_info = worktrees.iter().find(|wt| !wt.is_main).unwrap();
    assert!(!linked_info.is_current);
    assert_eq!(linked_info.branch.as_deref(), Some("wt-branch"));
    assert!(!linked_info.is_bare);
    assert!(!linked_info.is_detached);

    let clean = service.inspect_removal_readiness(&repo.snapshot, &linked_text, &NoCancellation);
    assert!(clean.is_success, "{:?}", clean.error_message);
    let clean_value = clean.readiness.unwrap();
    assert!(clean_value.can_remove && clean_value.is_clean);
    assert!(!clean_value.has_active_terminal);
    assert!(clean_value.reason.is_none());

    write_file(&linked, "dirty.txt", "dirty\n");
    let dirty = service
        .read(&repo.snapshot, &NoCancellation)
        .worktrees
        .unwrap();
    let dirty_info = dirty.into_iter().find(|wt| !wt.is_main).unwrap();
    let ready_dirty = service
        .inspect_removal_readiness(&repo.snapshot, &dirty_info.path, &NoCancellation)
        .readiness
        .unwrap();
    assert!(!ready_dirty.can_remove);
    assert!(!ready_dirty.is_clean);
    assert!(ready_dirty.reason.as_deref().unwrap().contains("本地改动"));
    let refused = service.remove(&repo.snapshot, &dirty_info.path, &NoCancellation);
    assert_eq!(
        refused.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert!(refused
        .error_message
        .unwrap()
        .contains("本地改动或未跟踪文件"));
    assert!(linked.exists());
    fs::remove_file(linked.join("dirty.txt")).unwrap();

    // 已锁定的 Worktree 在就绪检查中直接说明原因。
    git_ok(
        root,
        &[
            "worktree",
            "lock",
            "--reason",
            "busy elsewhere",
            &linked_text,
        ],
    );
    let locked = service
        .inspect_removal_readiness(&repo.snapshot, &linked_text, &NoCancellation)
        .readiness
        .unwrap();
    assert!(!locked.can_remove);
    assert!(locked.reason.as_deref().unwrap().contains("busy elsewhere"));
    git_ok(root, &["worktree", "unlock", &linked_text]);

    let removed = service.remove(&repo.snapshot, &linked_text, &NoCancellation);
    assert!(removed.is_success, "{:?}", removed.error_message);
    assert!(!linked.exists());
    assert_eq!(
        service
            .read(&repo.snapshot, &NoCancellation)
            .worktrees
            .unwrap()
            .len(),
        1
    );

    let mut parsed = augit_infrastructure::git::parse_worktrees(
        "worktree C:\\repo\\main\0HEAD abcdef\0branch refs/heads/main\0\0worktree C:\\repo\\link\0HEAD 123456\0detached\0locked reason here\0prunable gone\0\0",
        "C:\\repo\\main",
    )
    .unwrap();
    assert_eq!(parsed.len(), 2);
    assert!(parsed[0].is_current);
    // 传入 root 与记录字符串反斜杠形式应通过规范化路径相等。
    assert!(parsed[0].is_main);
    assert!(parsed[1].is_detached);
    assert!(parsed[1].is_locked);
    assert_eq!(parsed[1].lock_reason.as_deref(), Some("reason here"));
    assert!(parsed[1].is_prunable);
    assert_eq!(parsed[1].prune_reason.as_deref(), Some("gone"));
    parsed.clear();
    assert!(
        augit_infrastructure::git::parse_worktrees("bad-without-worktree\0", "C:\\repo").is_none()
    );
}

#[test]
fn git_worktree_blocks_current_main_and_active_terminal_then_validates_inputs() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    commit_file(root, "readme.txt", "base\n", "test: base");
    let linked_parent = tempfile::tempdir().unwrap();
    let sessions_dir = tempfile::tempdir().unwrap();
    let sessions = GitTerminalSessions::new(sessions_dir.path());
    let service = worktree_service(&repo, &sessions);
    let linked = linked_parent.path().join("terminal-linked");
    let linked_text = linked.to_string_lossy().into_owned();
    assert!(
        service
            .create(
                &repo.snapshot,
                &linked_text,
                &main_branch,
                Some("wt-terminal"),
                &NoCancellation
            )
            .is_success
    );

    let lease = sessions
        .try_acquire(&linked_text)
        .expect("测试取得模拟终端租约");
    let readiness = service
        .inspect_removal_readiness(&repo.snapshot, &linked_text, &NoCancellation)
        .readiness
        .unwrap();
    assert!(!readiness.can_remove);
    assert!(readiness.is_clean);
    assert!(readiness.has_active_terminal);
    assert!(readiness.reason.unwrap().contains("内置终端"));
    let blocked_remove = service.remove(&repo.snapshot, &linked_text, &NoCancellation);
    assert_eq!(
        blocked_remove.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert!(blocked_remove
        .error_message
        .unwrap()
        .contains("运行中的内置终端会话"));
    assert!(linked.exists());
    drop(lease);

    let linked_snapshot = GitRepositoryService::new(repo.runtime.clone())
        .unwrap()
        .inspect(&linked_text, &NoCancellation)
        .repository
        .unwrap();
    assert_eq!(linked_snapshot.kind, GitRepositoryKind::WorkingTree);
    let current_ready = service
        .inspect_removal_readiness(&linked_snapshot, &linked_text, &NoCancellation)
        .readiness
        .unwrap();
    assert!(!current_ready.can_remove);
    assert!(current_ready.reason.unwrap().contains("当前窗口正在使用"));
    let current_remove = service.remove(&linked_snapshot, &linked_text, &NoCancellation);
    assert_eq!(
        current_remove.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert!(current_remove.error_message.unwrap().contains("当前窗口"));

    let main_ready = service
        .inspect_removal_readiness(&linked_snapshot, &repo.root, &NoCancellation)
        .readiness
        .unwrap();
    assert!(!main_ready.can_remove);
    assert!(main_ready.reason.unwrap().contains("主工作树不能移除"));
    let main_remove = service.remove(&linked_snapshot, &repo.root, &NoCancellation);
    assert_eq!(
        main_remove.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert!(main_remove
        .error_message
        .unwrap()
        .contains("主工作树不能移除"));

    let missing = service.inspect_removal_readiness(
        &repo.snapshot,
        &linked_parent
            .path()
            .join("not-registered")
            .to_string_lossy(),
        &NoCancellation,
    );
    assert_eq!(
        missing.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        missing.error_message.as_deref(),
        Some("指定路径不是当前仓库登记的 Worktree。")
    );
    let empty = service.create(&repo.snapshot, " ", &main_branch, None, &NoCancellation);
    assert_eq!(
        empty.error_message.as_deref(),
        Some("Worktree 路径不能为空。")
    );
    let invalid_branch = service.create(
        &repo.snapshot,
        &linked_parent.path().join("invalid").to_string_lossy(),
        &main_branch,
        Some("bad..branch"),
        &NoCancellation,
    );
    assert_eq!(
        invalid_branch.error_message.as_deref(),
        Some("新 Worktree 分支名称不符合 Git 规则。")
    );
    let missing_source = service.create(
        &repo.snapshot,
        &linked_parent
            .path()
            .join("missing-source")
            .to_string_lossy(),
        "does-not-exist",
        None,
        &NoCancellation,
    );
    assert_eq!(
        missing_source.error_message.as_deref(),
        Some("Worktree 来源分支不存在或不是唯一提交。")
    );
    // 释放后可以正常安全移除。
    let removed = service.remove(&repo.snapshot, &linked_text, &NoCancellation);
    assert!(removed.is_success, "{:?}", removed.error_message);
}

fn paths_same(left: &str, right: &str) -> bool {
    augit_infrastructure::git::paths_equal(left, right)
}

fn operation_service(repo: &Repo) -> GitOperationService {
    GitOperationService::new(repo.runtime.clone()).unwrap()
}

fn setup_conflict_repo() -> (Repo, String, String) {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    commit_file(root, "shared.txt", "base\n", "test: base");
    git_ok(root, &["checkout", "-b", "topic"]);
    commit_file(root, "shared.txt", "topic\n", "test: topic change");
    git_ok(root, &["checkout", &main_branch]);
    commit_file(root, "shared.txt", "main\n", "test: main change");
    (repo, main_branch, "topic".to_owned())
}

#[test]
fn git_operation_merge_and_cherry_pick_conflicts_only_expose_real_actions() {
    let (repo, _main_branch, topic) = setup_conflict_repo();
    let root = Path::new(&repo.root);
    let service = operation_service(&repo);
    let main_before_merge = head(root);
    let merge = service.start(
        &repo.snapshot,
        &GitOperationRequest {
            kind: GitAdvancedOperationKind::Merge,
            revision: topic.clone(),
        },
        &NoCancellation,
    );
    assert!(!merge.is_success);
    let session = merge.session.unwrap();
    assert_eq!(session.kind, GitOperationKind::Merge);
    assert!(session.is_in_progress);
    assert!(session.has_conflicts);
    assert_eq!(session.conflict_files.len(), 1);
    assert_eq!(session.conflict_files[0].relative_path, "shared.txt");
    assert!(session.conflict_files[0].has_ancestor);
    assert!(session.conflict_files[0].has_yours);
    assert!(session.conflict_files[0].has_theirs);
    assert!(session.supports_continue);
    assert!(!session.can_continue);
    assert!(!session.can_skip);
    assert!(session.can_abort);
    assert!(!session.supports(GitOperationAction::Skip));

    let rejected_skip =
        service.execute_action(&repo.snapshot, GitOperationAction::Skip, &NoCancellation);
    assert_eq!(
        rejected_skip.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        rejected_skip.error_message.as_deref(),
        Some("当前 Git 操作不支持所选动作，仓库未被修改。")
    );
    assert_eq!(rejected_skip.session.unwrap().kind, GitOperationKind::Merge);

    // 第二个操作在冲突未解决时被拒绝。
    let nested = service.start(
        &repo.snapshot,
        &GitOperationRequest {
            kind: GitAdvancedOperationKind::Revert,
            revision: topic.clone(),
        },
        &NoCancellation,
    );
    assert_eq!(nested.failure_kind, GitOperationFailureKind::InvalidRequest);
    assert!(nested
        .error_message
        .as_deref()
        .unwrap()
        .contains("已有进行中的 Git 操作"));

    write_file(root, "shared.txt", "resolved merge\n");
    git_ok(root, &["add", "--", "shared.txt"]);
    let inspected = service.inspect(&repo.snapshot, &NoCancellation);
    assert!(inspected.is_success, "{:?}", inspected.error_message);
    let inspected_session = inspected.session.unwrap();
    assert_eq!(inspected_session.kind, GitOperationKind::Merge);
    assert!(!inspected_session.has_conflicts);
    assert!(inspected_session.can_continue);
    let continued = service.execute_action(
        &repo.snapshot,
        GitOperationAction::Continue,
        &NoCancellation,
    );
    assert!(continued.is_success, "{:?}", continued.error_message);
    assert_eq!(continued.session.unwrap().kind, GitOperationKind::None);
    assert_eq!(read_text(root, "shared.txt"), "resolved merge\n");

    // Cherry-pick 冲突可 Skip，回到操作前的 HEAD 与内容。
    git_ok(root, &["reset", "--hard", &main_before_merge]);
    let main_head = head(root);
    let cherry = service.start(
        &repo.snapshot,
        &GitOperationRequest {
            kind: GitAdvancedOperationKind::CherryPick,
            revision: topic.clone(),
        },
        &NoCancellation,
    );
    assert!(!cherry.is_success);
    let cherry_session = cherry.session.unwrap();
    assert_eq!(cherry_session.kind, GitOperationKind::CherryPick);
    assert!(cherry_session.can_skip);
    assert!(cherry_session.can_abort);
    assert!(cherry_session.supports_continue);
    let skipped = service.execute_action(&repo.snapshot, GitOperationAction::Skip, &NoCancellation);
    assert!(skipped.is_success, "{:?}", skipped.error_message);
    assert_eq!(head(root), main_head);
    assert_eq!(read_text(root, "shared.txt"), "main\n");
    assert_eq!(skipped.session.unwrap().kind, GitOperationKind::None);
}

#[test]
fn git_operation_rebase_conflict_continue_abort_progress_and_validation() {
    let (repo, main_branch, topic) = setup_conflict_repo();
    let root = Path::new(&repo.root);
    let service = operation_service(&repo);
    let request = GitOperationRequest {
        kind: GitAdvancedOperationKind::Rebase,
        revision: topic.clone(),
    };
    let started = service.start(&repo.snapshot, &request, &NoCancellation);
    assert!(!started.is_success);
    let session = started.session.unwrap();
    assert_eq!(session.kind, GitOperationKind::Rebase);
    assert!(session.has_conflicts);
    assert!(session.can_skip && session.can_abort && session.supports_continue);
    assert!(!session.can_continue);
    assert!(session.current_step.is_some(), "rebase-merge 进度应被读取");
    assert_eq!(session.total_steps, Some(1));

    let aborted =
        service.execute_action(&repo.snapshot, GitOperationAction::Abort, &NoCancellation);
    assert!(aborted.is_success, "{:?}", aborted.error_message);
    assert_eq!(aborted.session.unwrap().kind, GitOperationKind::None);
    assert_eq!(read_text(root, "shared.txt"), "main\n");
    let main_head = head(root);
    assert_eq!(
        git_ok(root, &["branch", "--show-current"]).trim(),
        main_branch
    );

    let restarted = service.start(&repo.snapshot, &request, &NoCancellation);
    assert!(!restarted.is_success);
    assert_eq!(restarted.session.unwrap().kind, GitOperationKind::Rebase);
    write_file(root, "shared.txt", "resolved rebase\n");
    git_ok(root, &["add", "--", "shared.txt"]);
    let inspected = service
        .inspect(&repo.snapshot, &NoCancellation)
        .session
        .unwrap();
    assert!(inspected.can_continue);
    assert!(!inspected.has_conflicts);
    let continued = service.execute_action(
        &repo.snapshot,
        GitOperationAction::Continue,
        &NoCancellation,
    );
    assert!(continued.is_success, "{:?}", continued.error_message);
    assert_eq!(continued.session.unwrap().kind, GitOperationKind::None);
    assert_ne!(head(root), main_head);
    assert_eq!(read_text(root, "shared.txt"), "resolved rebase\n");
    assert_eq!(
        git_ok(root, &["log", "-1", "--format=%s"]).trim(),
        "test: main change"
    );

    let invalid = service.start(
        &repo.snapshot,
        &GitOperationRequest {
            kind: GitAdvancedOperationKind::Merge,
            revision: "--force".to_owned(),
        },
        &NoCancellation,
    );
    assert_eq!(
        invalid.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        invalid.error_message.as_deref(),
        Some("目标提交、分支或标签无效。")
    );
    let missing = service.start(
        &repo.snapshot,
        &GitOperationRequest {
            kind: GitAdvancedOperationKind::Merge,
            revision: "does-not-exist".to_owned(),
        },
        &NoCancellation,
    );
    assert_eq!(
        missing.error_message.as_deref(),
        Some("指定提交、分支或标签不存在。")
    );
    let plain = GitRepositorySnapshot::plain_directory(&repo.root);
    let invalid_repo = service.inspect(&plain, &NoCancellation);
    assert_eq!(
        invalid_repo.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        invalid_repo.error_message.as_deref(),
        Some("高级 Git 操作只适用于具有工作区的 Git 仓库。")
    );
}

#[test]
fn git_operation_empty_cherry_pick_blocks_continue_until_skip() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    commit_file(root, "shared.txt", "base\n", "test: base");
    git_ok(root, &["checkout", "-b", "topic"]);
    let topic_commit = commit_file(root, "shared.txt", "topic\n", "test: topic");
    git_ok(root, &["checkout", &main_branch]);
    git_ok(root, &["cherry-pick", &topic_commit]);
    let service = operation_service(&repo);
    let started = service.start(
        &repo.snapshot,
        &GitOperationRequest {
            kind: GitAdvancedOperationKind::CherryPick,
            revision: topic_commit,
        },
        &NoCancellation,
    );
    assert!(!started.is_success);
    let session = started.session.unwrap();
    assert_eq!(session.kind, GitOperationKind::CherryPick);
    assert!(session.is_in_progress);
    assert!(!session.has_conflicts);
    assert!(session.can_skip);
    assert!(!session.can_continue);
    assert!(session.supports_continue);
    let skipped = service.execute_action(&repo.snapshot, GitOperationAction::Skip, &NoCancellation);
    assert!(skipped.is_success, "{:?}", skipped.error_message);
    assert_eq!(skipped.session.unwrap().kind, GitOperationKind::None);
}

#[test]
fn git_operation_smart_checkout_restores_changes_and_resolves_conflicts_via_continue() {
    // 非冲突场景：已跟踪修改和未跟踪文件随分支切换恢复，临时 stash 被删除。
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    commit_file(root, "shared.txt", "base\n", "test: base");
    commit_file(root, "other.txt", "base other\n", "test: other base");
    git_ok(root, &["checkout", "-b", "target"]);
    commit_file(root, "other.txt", "target other\n", "test: target");
    git_ok(root, &["checkout", &main_branch]);
    let service = operation_service(&repo);
    let clean_switch = service.smart_checkout(&repo.snapshot, "target", &NoCancellation);
    assert!(clean_switch.is_success, "{:?}", clean_switch.error_message);
    assert_eq!(clean_switch.session.unwrap().kind, GitOperationKind::None);
    assert_eq!(git_ok(root, &["branch", "--show-current"]).trim(), "target");
    assert_eq!(read_text(root, "other.txt"), "target other\n");
    git_ok(root, &["checkout", &main_branch]);

    write_file(root, "shared.txt", "local change\n");
    write_file(root, "local-new.txt", "untracked local\n");
    let switched = service.smart_checkout(&repo.snapshot, "target", &NoCancellation);
    assert!(switched.is_success, "{:?}", switched.error_message);
    assert_eq!(switched.session.unwrap().kind, GitOperationKind::None);
    assert_eq!(git_ok(root, &["branch", "--show-current"]).trim(), "target");
    assert_eq!(read_text(root, "shared.txt"), "local change\n");
    assert_eq!(read_text(root, "other.txt"), "target other\n");
    assert_eq!(read_text(root, "local-new.txt"), "untracked local\n");
    assert!(git_ok(root, &["stash", "list"]).trim().is_empty());

    // 冲突场景：恢复冲突保留带标记 stash，外部解决并暂存后 Continue 再删除 stash。
    let (conflict_repo, _main_branch, _) = setup_conflict_repo();
    let conflict_root = Path::new(&conflict_repo.root);
    let main_branch = git_ok(conflict_root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    let conflict_service = operation_service(&conflict_repo);
    write_file(conflict_root, "shared.txt", "local conflicting edit\n");
    let conflicted =
        conflict_service.smart_checkout(&conflict_repo.snapshot, "topic", &NoCancellation);
    assert!(!conflicted.is_success);
    let session = conflicted.session.unwrap();
    assert_eq!(session.kind, GitOperationKind::SmartCheckout);
    assert!(session.is_in_progress);
    assert!(session.has_conflicts);
    assert!(session.supports_continue);
    assert!(!session.can_continue);
    assert!(!session.can_skip);
    assert!(!session.can_abort);
    let stash_list = git_ok(conflict_root, &["stash", "list", "--format=%gs"]);
    assert!(stash_list.contains("Augit Smart Checkout "), "{stash_list}");
    assert_eq!(
        git_ok(conflict_root, &["branch", "--show-current"]).trim(),
        "topic"
    );

    // 新的服务实例（模拟桥接每请求新建）通过 stash 标记恢复 Smart Checkout 会话。
    let fresh_service = operation_service(&conflict_repo);
    let detected = fresh_service.inspect(&conflict_repo.snapshot, &NoCancellation);
    assert_eq!(
        detected.session.as_ref().unwrap().kind,
        GitOperationKind::SmartCheckout
    );
    write_file(conflict_root, "shared.txt", "resolved smart checkout\n");
    git_ok(conflict_root, &["add", "--", "shared.txt"]);
    let after_resolve = fresh_service.inspect(&conflict_repo.snapshot, &NoCancellation);
    let ready_session = after_resolve.session.unwrap();
    assert!(ready_session.can_continue);
    assert!(!ready_session.has_conflicts);
    let completed = fresh_service.execute_action(
        &conflict_repo.snapshot,
        GitOperationAction::Continue,
        &NoCancellation,
    );
    assert!(completed.is_success, "{:?}", completed.error_message);
    assert_eq!(completed.session.unwrap().kind, GitOperationKind::None);
    assert_eq!(
        read_text(conflict_root, "shared.txt"),
        "resolved smart checkout\n"
    );
    assert!(git_ok(conflict_root, &["stash", "list"]).trim().is_empty());
    let _ = main_branch;
}
