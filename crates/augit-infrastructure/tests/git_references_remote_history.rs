//! 分支标签、Remote、历史/筛选/Blame/比较契约测试。

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use augit_core::git::{
    GitChangeKind, GitComparisonRequest, GitDiffContentStatus, GitHistoryFilter, GitHistoryRequest,
    GitOperationFailureKind, GitPullMode, GitReferenceKind, GitRepositorySnapshot, GitRuntimeInfo,
};
use augit_infrastructure::git::{
    parse_remotes, GitCommandMode, GitCommandRunner, GitExecutableLocator, GitHistoryService,
    GitReferenceService, GitRemoteService, GitRepositoryService, GitStatusService, NoCancellation,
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

fn git_with_env(root: &Path, arguments: &[&str], envs: &[(&str, &str)]) -> String {
    let mut command = Command::new(executable());
    command
        .current_dir(root)
        .args(arguments)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0");
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {:?} 失败: {}",
        arguments,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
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

fn commit_file(root: &Path, relative_path: &str, content: &str, message: &str) -> String {
    write_file(root, relative_path, content);
    git_ok(root, &["add", "--", relative_path]);
    git_ok(root, &["commit", "-m", message]);
    git_ok(root, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn head(root: &Path) -> String {
    git_ok(root, &["rev-parse", "HEAD"]).trim().to_owned()
}

#[test]
fn git_reference_service_manages_branches_tracking_tags_and_my_branches() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let service = GitReferenceService::new(repo.runtime.clone()).unwrap();
    let base = commit_file(root, "base.txt", "base\n", "test: base");
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    let initial = service.read(&repo.snapshot, &NoCancellation);
    assert!(initial.is_success, "{:?}", initial.error_message);
    let snapshot = initial.snapshot.unwrap();
    assert_eq!(snapshot.branches.len(), 1);
    assert!(snapshot.branches[0].is_current);
    assert_eq!(snapshot.branches[0].name, main_branch);
    assert_eq!(snapshot.branches[0].commit_hash, base);

    let created = service.create_branch(&repo.snapshot, "feature", None, &NoCancellation);
    assert!(created.is_success, "{:?}", created.error_message);
    assert!(
        !service
            .read(&repo.snapshot, &NoCancellation)
            .snapshot
            .unwrap()
            .branches[0]
            .is_current
    );
    assert!(
        service
            .switch_branch(&repo.snapshot, "feature", &NoCancellation)
            .is_success
    );
    let _feature_commit = commit_file(root, "feature.txt", "mine\n", "feat: mine");
    assert!(
        service
            .rename_branch(&repo.snapshot, "feature", "renamed", &NoCancellation)
            .is_success
    );
    let renamed = service
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    assert!(renamed
        .branches
        .iter()
        .any(|branch| branch.name == "renamed" && branch.is_current));
    assert!(
        service
            .switch_branch(&repo.snapshot, &main_branch, &NoCancellation)
            .is_success
    );
    let mine = service.read_my_branches(&repo.snapshot, &NoCancellation);
    assert!(mine.is_success, "{:?}", mine.error_message);
    assert_eq!(mine.author.as_deref(), Some("augit-tests@example.invalid"));
    assert_eq!(mine.mine, vec!["renamed".to_owned()]);
    let rejected = service.delete_branch(&repo.snapshot, "renamed", false, &NoCancellation);
    assert!(!rejected.is_success);
    assert!(
        service
            .delete_branch(&repo.snapshot, "renamed", true, &NoCancellation)
            .is_success
    );

    assert!(
        service
            .create_branch(&repo.snapshot, "-bad", None, &NoCancellation)
            .failure_kind
            == GitOperationFailureKind::InvalidRequest
    );
    let before_bad = head(root);
    assert!(
        !service
            .checkout_reference(&repo.snapshot, "does-not-exist", &NoCancellation)
            .is_success
    );
    assert_eq!(head(root), before_bad);

    // 标签：轻量标签与说明标签，以及按标签分离 HEAD 检出。
    let light = service.create_tag(&repo.snapshot, "v1-light", None, None, &NoCancellation);
    assert!(light.is_success, "{:?}", light.error_message);
    let annotated = service.create_tag(
        &repo.snapshot,
        "v2-annotated",
        Some("HEAD"),
        Some("release note"),
        &NoCancellation,
    );
    assert!(annotated.is_success, "{:?}", annotated.error_message);
    let refs = service
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    let light_tag = refs.tags.iter().find(|tag| tag.name == "v1-light").unwrap();
    assert!(!light_tag.is_annotated);
    assert_eq!(light_tag.commit_hash, base);
    let annotated_tag = refs
        .tags
        .iter()
        .find(|tag| tag.name == "v2-annotated")
        .unwrap();
    assert!(annotated_tag.is_annotated);
    assert_eq!(annotated_tag.message.as_deref(), Some("release note"));
    assert_eq!(annotated_tag.commit_hash, head(root));
    let detached = service.checkout_reference(&repo.snapshot, "v2-annotated", &NoCancellation);
    assert!(detached.is_success, "{:?}", detached.error_message);
    let status = GitStatusService::new(repo.runtime.clone())
        .unwrap()
        .read(&repo.snapshot, &NoCancellation)
        .snapshot
        .unwrap();
    assert!(status.is_detached);
    assert!(
        service
            .switch_branch(&repo.snapshot, &main_branch, &NoCancellation)
            .is_success
    );
    assert!(
        service
            .delete_local_tag(&repo.snapshot, "v1-light", &NoCancellation)
            .is_success
    );
    assert!(
        !service
            .delete_local_tag(&repo.snapshot, "v1-light", &NoCancellation)
            .is_success
    );
    assert!(
        !service
            .create_tag(&repo.snapshot, "bad..tag", None, None, &NoCancellation)
            .is_success
    );
    assert!(
        !service
            .create_tag(
                &repo.snapshot,
                "v3-missing",
                Some("missing"),
                None,
                &NoCancellation
            )
            .is_success
    );
    assert!(
        !service
            .create_tag(&repo.snapshot, "-force", None, None, &NoCancellation)
            .is_success
    );

    // 没有明确用户配置时给出可读原因。
    git_ok(root, &["config", "user.email", ""]);
    git_ok(root, &["config", "user.name", ""]);
    let no_user = service.read_my_branches(&repo.snapshot, &NoCancellation);
    assert!(!no_user.is_success);
    assert!(no_user.error_message.unwrap().contains("没有配置 Git 用户"));
}

#[test]
fn git_remote_service_configures_fetches_pulls_pushes_and_previews() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    let c1 = commit_file(root, "readme.txt", "one\n", "feat: one");
    let remote_dir = tempfile::tempdir().unwrap();
    let remote_path = remote_dir.path().join("origin.git");
    fs::create_dir_all(&remote_path).unwrap();
    git_ok(&remote_path, &["init", "--bare"]);
    let remote_text = remote_path.to_string_lossy().into_owned();
    let service = GitRemoteService::new(repo.runtime.clone()).unwrap();

    let no_remote_preview = service.read_push_preview(&repo.snapshot, None, &NoCancellation);
    assert!(!no_remote_preview.is_success);
    assert!(no_remote_preview.can_define_remote);
    assert_eq!(
        no_remote_preview.error_message.as_deref(),
        Some("当前仓库未配置远端，请先定义远端。")
    );
    assert!(no_remote_preview.local_reference.is_some());

    let added = service.add_remote(
        &repo.snapshot,
        "origin",
        &remote_text,
        Some(&format!("{remote_text}-push")),
        &NoCancellation,
    );
    assert!(added.is_success, "{:?}", added.error_message);
    let remotes = added.actual_remotes.unwrap();
    assert_eq!(remotes[0].fetch_url, remote_text);
    assert_eq!(remotes[0].push_url, format!("{remote_text}-push"));
    let updated = service.update_remote(
        &repo.snapshot,
        "origin",
        "upstream",
        &remote_text,
        Some(&remote_text),
        &NoCancellation,
    );
    assert!(updated.is_success, "{:?}", updated.error_message);
    let updated_remotes = updated.actual_remotes.unwrap();
    assert_eq!(updated_remotes[0].name, "upstream");
    assert_eq!(updated_remotes[0].push_url, remote_text);
    let push = service.push(
        &repo.snapshot,
        Some("upstream"),
        Some(&main_branch),
        &NoCancellation,
    );
    assert!(push.is_success, "{:?}", push.error_message);
    assert_eq!(
        git_ok(
            &remote_path,
            &["rev-parse", &format!("refs/heads/{main_branch}")]
        )
        .trim(),
        c1
    );
    assert!(
        service
            .set_tracking(
                &repo.snapshot,
                &main_branch,
                "upstream",
                &main_branch,
                &NoCancellation
            )
            .is_success
    );
    // Push 后远端跟踪引用存在；没有新提交时预览为空。
    let preview = service.read_push_preview(&repo.snapshot, None, &NoCancellation);
    assert!(preview.is_success, "{:?}", preview.error_message);
    let preview_value = preview.preview.unwrap();
    assert_eq!(preview_value.remote_name, "upstream");
    assert_eq!(
        preview_value.remote_reference,
        format!("refs/heads/{main_branch}")
    );
    assert!(preview_value.commits.is_empty());

    // 从第二份克隆推进远端，再通过 Fetch / Pull 更新当前仓库。
    let other_dir = tempfile::tempdir().unwrap();
    let other_path = other_dir.path().join("other");
    git_ok(
        other_dir.path(),
        &["clone", &remote_text, &other_path.to_string_lossy()],
    );
    git_ok(&other_path, &["config", "user.name", "Remote Author"]);
    git_ok(
        &other_path,
        &["config", "user.email", "remote@example.invalid"],
    );
    let c2 = commit_file(&other_path, "remote.txt", "remote\n", "feat: remote");
    git_ok(&other_path, &["push", "origin", &main_branch]);

    let fetched = service.fetch(&repo.snapshot, Some("upstream"), &NoCancellation);
    assert!(fetched.is_success, "{:?}", fetched.error_message);
    let preview = service.read_push_preview(&repo.snapshot, None, &NoCancellation);
    // 当前本地分支仍在上游跟踪提交，无待推送提交；Pull 快进后得到远端文件。
    assert!(preview.is_success, "{:?}", preview.error_message);
    assert!(preview.preview.unwrap().commits.is_empty());
    let remote_tracking_ref = format!("refs/remotes/upstream/{main_branch}");
    assert_eq!(
        git_ok(root, &["rev-parse", &remote_tracking_ref]).trim(),
        c2
    );
    let pulled = service.pull(
        &repo.snapshot,
        GitPullMode::FastForwardOnly,
        &NoCancellation,
    );
    assert!(pulled.is_success, "{:?}", pulled.error_message);
    assert_eq!(head(root), c2);
    assert_eq!(
        fs::read_to_string(root.join("remote.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "remote\n"
    );

    // Update Selected：按上游 refspec 只快进指定本地分支。
    git_ok(root, &["branch", "update-me", &c1]);
    assert!(
        service
            .read_remotes(&repo.snapshot, &NoCancellation)
            .is_success
    );
    // 给 update-me 设置跟踪需要先让远端跟踪引用存在（已由 fetch 创建）。
    let set_tracking = service.set_tracking(
        &repo.snapshot,
        "update-me",
        "upstream",
        &main_branch,
        &NoCancellation,
    );
    assert!(set_tracking.is_success, "{:?}", set_tracking.error_message);
    let fetched_branch = service.fetch_branch(&repo.snapshot, "update-me", &NoCancellation);
    assert!(
        fetched_branch.is_success,
        "{:?}",
        fetched_branch.error_message
    );
    assert_eq!(
        git_ok(root, &["rev-parse", "refs/heads/update-me"]).trim(),
        c2
    );
    let no_upstream = service.fetch_branch(&repo.snapshot, "no-such-branch", &NoCancellation);
    assert_eq!(
        no_upstream.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );

    // 远端分支引用推送与标签预览/推送删除。
    let pushed_ref = service.push_ref(
        &repo.snapshot,
        "upstream",
        &format!("refs/heads/{main_branch}"),
        "refs/heads/pushed-ref",
        &NoCancellation,
    );
    assert!(pushed_ref.is_success, "{:?}", pushed_ref.error_message);
    assert_eq!(
        git_ok(&remote_path, &["rev-parse", "refs/heads/pushed-ref"]).trim(),
        c2
    );
    let reference_service = GitReferenceService::new(repo.runtime.clone()).unwrap();
    assert!(
        reference_service
            .create_tag(
                &repo.snapshot,
                "v1",
                Some("HEAD"),
                Some("tag msg"),
                &NoCancellation
            )
            .is_success
    );
    let tag_preview = service
        .read_push_preview(&repo.snapshot, Some("refs/tags/v1"), &NoCancellation)
        .preview
        .unwrap();
    assert_eq!(tag_preview.local_reference, "refs/tags/v1");
    assert_eq!(tag_preview.remote_name, "upstream");
    assert_eq!(tag_preview.remote_reference, "refs/tags/v1");
    assert_eq!(tag_preview.commits.len(), 1);
    assert_eq!(tag_preview.commits[0].subject, "feat: remote");
    assert!(
        reference_service
            .push_tag(&repo.snapshot, "upstream", "v1", &NoCancellation)
            .is_success
    );
    assert_eq!(
        git_ok(&remote_path, &["rev-parse", "refs/tags/v1^{}"]).trim(),
        c2
    );
    assert!(
        reference_service
            .delete_remote_tag(&repo.snapshot, "upstream", "v1", &NoCancellation)
            .is_success
    );
    assert!(!run_git(&remote_path, &["rev-parse", "--verify", "refs/tags/v1"]).is_success());
    assert!(
        service
            .pull(&repo.snapshot, GitPullMode::Merge, &NoCancellation)
            .is_success
    );
    assert!(
        service
            .pull(&repo.snapshot, GitPullMode::Rebase, &NoCancellation)
            .is_success
    );

    // Detached HEAD 无法生成默认 Push 目标。
    git_ok(root, &["checkout", "--detach", &c2]);
    let detached = service.read_push_preview(&repo.snapshot, None, &NoCancellation);
    assert!(!detached.is_success);
    assert!(detached.error_message.unwrap().contains("detached HEAD"));

    let validation = service.push(&repo.snapshot, None, Some("some-branch"), &NoCancellation);
    assert_eq!(
        validation.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert!(
        service
            .push_ref(
                &repo.snapshot,
                "upstream",
                "HEAD",
                "refs/heads/x",
                &NoCancellation
            )
            .failure_kind
            == GitOperationFailureKind::InvalidRequest
    );
    assert!(
        service
            .fetch(&repo.snapshot, Some("--all"), &NoCancellation)
            .failure_kind
            == GitOperationFailureKind::InvalidRequest
    );
    assert!(
        service
            .delete_remote(&repo.snapshot, "upstream", &NoCancellation)
            .is_success
    );
    assert!(service
        .read_remotes(&repo.snapshot, &NoCancellation)
        .remotes
        .unwrap()
        .is_empty());
    assert!(git_ok(root, &["branch", "--show-current"])
        .trim()
        .is_empty());
}

#[test]
fn git_remote_parser_preserves_distinct_fetch_and_push_urls() {
    let remotes = parse_remotes(
        "zeta\thttps://example.invalid/z.git (fetch)\nalpha\tssh://example.invalid/a.git (fetch)\nzeta\thttps://push.invalid/z.git (push)\nalpha\tssh://example.invalid/a.git (push)\n",
    )
    .unwrap();
    assert_eq!(remotes.len(), 2);
    assert_eq!(remotes[0].name, "alpha");
    assert_eq!(remotes[0].fetch_url, "ssh://example.invalid/a.git");
    assert_eq!(remotes[0].push_url, "ssh://example.invalid/a.git");
    assert_eq!(remotes[1].name, "zeta");
    assert_eq!(remotes[1].fetch_url, "https://example.invalid/z.git");
    assert_eq!(remotes[1].push_url, "https://push.invalid/z.git");
    assert!(parse_remotes("broken line\n").is_none());
    assert!(parse_remotes("only\thttps://example.invalid/a.git (fetch)\n").is_none());
    let remotes = parse_remotes("").unwrap();
    assert!(remotes.is_empty());
}

struct HistoryFixture {
    repo: Repo,
    main_branch: String,
    c1: String,
    c2: String,
    c3: String,
    c4: String,
}

fn history_fixture() -> HistoryFixture {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let main_branch = git_ok(root, &["branch", "--show-current"])
        .trim()
        .to_owned();
    let c1 = commit_file(root, "a.txt", "line one\nline two\n", "feat: initial");
    let c2 = commit_file(root, "docs/b.txt", "second file\n", "fix: SECOND change");
    git_ok(root, &["checkout", "-b", "feature"]);
    write_file(root, "feature.txt", "feature one\n");
    git_ok(root, &["add", "--", "feature.txt"]);
    git_with_env(
        root,
        &["commit", "-m", "feat: by other author"],
        &[
            ("GIT_AUTHOR_NAME", "Other Person"),
            ("GIT_AUTHOR_EMAIL", "other@example.invalid"),
        ],
    );
    let feature_tip = head(root);
    let c3 = feature_tip.clone();
    git_ok(root, &["checkout", &main_branch]);
    let c4 = commit_file(root, "main.txt", "main line\n", "feat: main work");
    git_ok(root, &["update-ref", "refs/remotes/origin/main", &c2]);
    git_ok(
        root,
        &[
            "config",
            "remote.origin.url",
            "https://example.invalid/origin.git",
        ],
    );
    git_ok(
        root,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    git_ok(root, &["tag", "-a", "v1", &c2, "-m", "release one"]);
    HistoryFixture {
        repo,
        main_branch,
        c1,
        c2,
        c3,
        c4,
    }
}

#[test]
fn git_history_service_paginates_filters_ranges_hashes_graph_and_refs() {
    let fixture = history_fixture();
    let service = GitHistoryService::new(fixture.repo.runtime.clone()).unwrap();
    let page0 = service
        .read_page(
            &fixture.repo.snapshot,
            &GitHistoryRequest {
                page: 0,
                page_size: 2,
                filter: None,
            },
            &NoCancellation,
        )
        .page
        .unwrap();
    assert_eq!(page0.entries.len(), 2);
    assert!(page0.has_next_page);
    assert!(!page0.has_previous_page);
    let page1 = service
        .read_page(
            &fixture.repo.snapshot,
            &GitHistoryRequest {
                page: 1,
                page_size: 2,
                filter: None,
            },
            &NoCancellation,
        )
        .page
        .unwrap();
    assert_eq!(page1.entries.len(), 2);
    assert!(!page1.has_next_page);
    assert!(page1.has_previous_page);
    let all = service
        .read_page(
            &fixture.repo.snapshot,
            &GitHistoryRequest::default(),
            &NoCancellation,
        )
        .page
        .unwrap();
    assert_eq!(all.entries.len(), 4);
    let order: Vec<String> = all
        .entries
        .iter()
        .map(|entry| entry.full_hash.clone())
        .collect();
    for (index, entry) in all.entries.iter().enumerate() {
        for parent in &entry.parent_hashes {
            if let Some(parent_index) = order.iter().position(|hash| hash == parent) {
                assert!(parent_index > index, "父提交必须晚于子提交出现");
            }
        }
    }
    let entry_c2 = all
        .entries
        .iter()
        .find(|entry| entry.full_hash == fixture.c2)
        .unwrap();
    assert!(entry_c2
        .references
        .iter()
        .any(|r| r.kind == GitReferenceKind::Tag && r.name == "v1"));
    assert!(entry_c2
        .references
        .iter()
        .any(|r| r.kind == GitReferenceKind::RemoteBranch && r.name == "origin/main"));
    assert!(all.entries.iter().any(|entry| entry
        .references
        .iter()
        .any(|r| r.kind == GitReferenceKind::LocalBranch
            && r.name == fixture.main_branch
            && r.is_head)));
    let entry_c3 = all
        .entries
        .iter()
        .find(|entry| entry.full_hash == fixture.c3)
        .unwrap();
    assert_eq!(entry_c3.author_name, "Other Person");
    assert_eq!(entry_c3.author_email, "other@example.invalid");
    assert_eq!(entry_c3.committer_name, "Augit Tests");
    assert_eq!(entry_c3.committer_email, "augit-tests@example.invalid");

    let page_result = |filter: GitHistoryFilter| {
        service
            .read_page(
                &fixture.repo.snapshot,
                &GitHistoryRequest {
                    filter: Some(filter),
                    ..GitHistoryRequest::default()
                },
                &NoCancellation,
            )
            .page
            .unwrap()
    };
    let message = page_result(GitHistoryFilter {
        message: Some("second".to_owned()),
        ..GitHistoryFilter::default()
    });
    assert_eq!(message.entries.len(), 1);
    assert_eq!(message.entries[0].full_hash, fixture.c2);
    let author = page_result(GitHistoryFilter {
        author: Some("other person".to_owned()),
        ..GitHistoryFilter::default()
    });
    assert_eq!(author.entries.len(), 1);
    assert_eq!(author.entries[0].full_hash, fixture.c3);
    let authors = page_result(GitHistoryFilter {
        authors: Some(vec!["Augit Tests".to_owned(), "Other Person".to_owned()]),
        ..GitHistoryFilter::default()
    });
    assert_eq!(authors.entries.len(), 4);
    let branch = page_result(GitHistoryFilter {
        branch: Some("feature".to_owned()),
        ..GitHistoryFilter::default()
    });
    assert_eq!(branch.entries.len(), 3);
    assert!(branch
        .entries
        .iter()
        .any(|entry| entry.full_hash == fixture.c3));
    let branches = page_result(GitHistoryFilter {
        branches: Some(vec!["feature".to_owned(), fixture.main_branch.clone()]),
        ..GitHistoryFilter::default()
    });
    assert_eq!(branches.entries.len(), 4);
    let missing_branch = page_result(GitHistoryFilter {
        branch: Some("no-such-branch".to_owned()),
        ..GitHistoryFilter::default()
    });
    assert!(missing_branch.entries.is_empty());
    let path = page_result(GitHistoryFilter {
        file_path: Some("docs/b.txt".to_owned()),
        ..GitHistoryFilter::default()
    });
    assert_eq!(path.entries.len(), 1);
    assert_eq!(path.entries[0].full_hash, fixture.c2);
    let paths = page_result(GitHistoryFilter {
        paths: Some(vec!["docs/b.txt".to_owned(), "feature.txt".to_owned()]),
        ..GitHistoryFilter::default()
    });
    assert_eq!(paths.entries.len(), 2);
    let range = page_result(GitHistoryFilter {
        range_exclusive: Some(fixture.c1.clone()),
        range_inclusive: Some(fixture.main_branch.clone()),
        ..GitHistoryFilter::default()
    });
    assert_eq!(range.entries.len(), 2);
    assert!(range
        .entries
        .iter()
        .any(|entry| entry.full_hash == fixture.c2));
    assert!(range
        .entries
        .iter()
        .any(|entry| entry.full_hash == fixture.c4));
    let half_range = service.read_page(
        &fixture.repo.snapshot,
        &GitHistoryRequest {
            filter: Some(GitHistoryFilter {
                range_exclusive: Some("HEAD~1".to_owned()),
                ..GitHistoryFilter::default()
            }),
            ..GitHistoryRequest::default()
        },
        &NoCancellation,
    );
    assert_eq!(
        half_range.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        half_range.error_message.as_deref(),
        Some("范围筛选需要同时给出两端引用。")
    );
    let hash_filter = page_result(GitHistoryFilter {
        hash: Some(format!(
            "{}, {};{}",
            &fixture.c3[..7],
            &fixture.c1[..8],
            &fixture.c3[..9]
        )),
        message: Some("no-message-matches".to_owned()),
        branch: Some("feature".to_owned()),
        ..GitHistoryFilter::default()
    });
    assert_eq!(hash_filter.entries.len(), 2);
    assert!(hash_filter
        .entries
        .iter()
        .any(|entry| entry.full_hash == fixture.c3));
    assert!(hash_filter
        .entries
        .iter()
        .any(|entry| entry.full_hash == fixture.c1));
    let hash_fallback = page_result(GitHistoryFilter {
        hash: Some("not-a-hash".to_owned()),
        message: Some("main work".to_owned()),
        ..GitHistoryFilter::default()
    });
    assert_eq!(hash_fallback.entries.len(), 1);
    assert_eq!(hash_fallback.entries[0].full_hash, fixture.c4);
    let now = chrono::Utc::now();
    let since_recent = page_result(GitHistoryFilter {
        since: Some(
            (now - chrono::Duration::days(1)).to_rfc3339_opts(chrono::SecondsFormat::Nanos, false),
        ),
        until: Some(
            (now + chrono::Duration::days(1)).to_rfc3339_opts(chrono::SecondsFormat::Nanos, false),
        ),
        ..GitHistoryFilter::default()
    });
    assert_eq!(since_recent.entries.len(), 4);
    let past = page_result(GitHistoryFilter {
        until: Some("2000-01-01T00:00:00.0000000+00:00".to_owned()),
        ..GitHistoryFilter::default()
    });
    assert!(past.entries.is_empty());
    let escaped = service.read_page(
        &fixture.repo.snapshot,
        &GitHistoryRequest {
            filter: Some(GitHistoryFilter {
                file_path: Some("../outside.txt".to_owned()),
                ..GitHistoryFilter::default()
            }),
            ..GitHistoryRequest::default()
        },
        &NoCancellation,
    );
    assert_eq!(
        escaped.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        escaped.error_message.as_deref(),
        Some("历史筛选的文件路径越过了仓库边界。")
    );
    let invalid_page = service.read_page(
        &fixture.repo.snapshot,
        &GitHistoryRequest {
            page: -1,
            page_size: 100,
            filter: None,
        },
        &NoCancellation,
    );
    assert_eq!(
        invalid_page.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );

    let authors_result = service.read_authors(&fixture.repo.snapshot, &NoCancellation);
    assert!(
        authors_result.is_success,
        "{:?}",
        authors_result.error_message
    );
    let names: Vec<&str> = authors_result
        .authors
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    assert_eq!(names, vec!["Augit Tests", "Other Person"]);
    assert!(authors_result
        .authors
        .iter()
        .any(|a| a.email == "other@example.invalid"));
}

#[test]
fn git_history_service_reads_details_blame_file_diff_compare_unpushed_and_limits() {
    let fixture = history_fixture();
    let root = Path::new(&fixture.repo.root);
    let service = GitHistoryService::new(fixture.repo.runtime.clone()).unwrap();
    let details = service.read_commit(&fixture.repo.snapshot, "HEAD", &NoCancellation);
    assert!(details.is_success, "{:?}", details.error_message);
    let details = details.details.unwrap();
    assert_eq!(details.commit.full_hash, fixture.c4);
    assert_eq!(details.body, "feat: main work");
    assert_eq!(details.files.len(), 1);
    assert_eq!(details.files[0].kind, GitChangeKind::Added);
    assert_eq!(details.files[0].relative_path, "main.txt");
    let bad_commit = service.read_commit(&fixture.repo.snapshot, "missing", &NoCancellation);
    assert_eq!(
        bad_commit.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        bad_commit.error_message.as_deref(),
        Some("指定提交不存在或不是唯一提交。")
    );
    let root_detail = service.read_commit(&fixture.repo.snapshot, &fixture.c1, &NoCancellation);
    assert!(root_detail.is_success);
    assert!(root_detail.details.unwrap().commit.parent_hashes.is_empty());
    let root_diff = service.read_commit_file_diff(
        &fixture.repo.snapshot,
        &fixture.c1,
        "a.txt",
        false,
        &NoCancellation,
    );
    assert!(root_diff.is_success, "{:?}", root_diff.error_message);
    let root_doc = root_diff.document.unwrap();
    assert_eq!(root_doc.status, GitDiffContentStatus::Ready);
    assert!(root_doc.unified_patch.unwrap().contains("+line one"));
    assert_eq!(root_doc.base_revision, format!("{}^", fixture.c1));

    let compare = service.compare(
        &fixture.repo.snapshot,
        &GitComparisonRequest {
            base_revision: fixture.c1.clone(),
            target_revision: Some(fixture.c2.clone()),
            relative_path: Some("docs/b.txt".to_owned()),
            ignore_whitespace: false,
        },
        &NoCancellation,
    );
    assert!(compare.is_success, "{:?}", compare.error_message);
    assert_eq!(
        compare.document.unwrap().status,
        GitDiffContentStatus::Ready
    );
    write_file(root, "docs/b.txt", "second file changed\n");
    let working = service.compare(
        &fixture.repo.snapshot,
        &GitComparisonRequest {
            base_revision: fixture.c2.clone(),
            target_revision: None,
            relative_path: Some("docs/b.txt".to_owned()),
            ignore_whitespace: false,
        },
        &NoCancellation,
    );
    assert!(working
        .document
        .unwrap()
        .unified_patch
        .unwrap()
        .contains("+second file changed"));
    write_file(root, "docs/b.txt", "second    file\n");
    let ignored = service
        .compare(
            &fixture.repo.snapshot,
            &GitComparisonRequest {
                base_revision: fixture.c2.clone(),
                target_revision: None,
                relative_path: Some("docs/b.txt".to_owned()),
                ignore_whitespace: true,
            },
            &NoCancellation,
        )
        .document
        .unwrap();
    assert!(ignored.unified_patch.as_deref().unwrap_or("").is_empty());
    write_file(root, "docs/b.txt", "second file\n");
    let missing_base = service.compare(
        &fixture.repo.snapshot,
        &GitComparisonRequest {
            base_revision: "missing".to_owned(),
            target_revision: None,
            relative_path: None,
            ignore_whitespace: false,
        },
        &NoCancellation,
    );
    assert_eq!(
        missing_base.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        missing_base.error_message.as_deref(),
        Some("比较的基准引用不存在或不是唯一提交。")
    );
    let escaped = service.compare(
        &fixture.repo.snapshot,
        &GitComparisonRequest {
            base_revision: "HEAD".to_owned(),
            target_revision: None,
            relative_path: Some("../outside".to_owned()),
            ignore_whitespace: false,
        },
        &NoCancellation,
    );
    assert_eq!(
        escaped.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );

    // Blame 逐行归属与上一个修订。
    commit_file(root, "lines.txt", "first\nsecond\n", "test: lines base");
    write_file(root, "lines.txt", "first changed\nsecond\n");
    git_ok(root, &["add", "--", "lines.txt"]);
    git_ok(root, &["commit", "-m", "feat: first line"]);
    let blame = service.read_blame(&fixture.repo.snapshot, "lines.txt", None, &NoCancellation);
    assert!(blame.is_success, "{:?}", blame.error_message);
    let blame_lines = blame.lines.unwrap();
    assert_eq!(blame_lines.len(), 2);
    assert_eq!(blame_lines[0].content, "first changed");
    assert_eq!(blame_lines[1].content, "second");
    assert_ne!(blame_lines[0].commit_hash, blame_lines[1].commit_hash);
    assert!(!blame_lines[0].previous_revision.is_empty());
    assert_eq!(blame_lines[1].previous_revision, "");
    let committed_seconds = git_ok(root, &["show", "-s", "--format=%ct", "HEAD"])
        .trim()
        .to_owned();
    let blame_committer = blame_lines[0].committer_date.as_deref().unwrap();
    let parsed = chrono::DateTime::parse_from_rfc3339(blame_committer).unwrap();
    assert_eq!(parsed.timestamp().to_string(), committed_seconds);
    assert_eq!(blame_lines[0].relative_path, "lines.txt");
    let blame_head = service.read_blame(
        &fixture.repo.snapshot,
        "lines.txt",
        Some("HEAD"),
        &NoCancellation,
    );
    assert!(blame_head.is_success);
    let blame_missing_rev = service.read_blame(
        &fixture.repo.snapshot,
        "lines.txt",
        Some("missing"),
        &NoCancellation,
    );
    assert_eq!(
        blame_missing_rev.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    let blame_escape =
        service.read_blame(&fixture.repo.snapshot, "../outside", None, &NoCancellation);
    assert_eq!(
        blame_escape.failure_kind,
        GitOperationFailureKind::InvalidRequest
    );
    assert_eq!(
        blame_escape.error_message.as_deref(),
        Some("Blame 文件路径越过了仓库边界。")
    );
    assert_eq!(
        service
            .resolve_parent_revision(&fixture.repo.root, &fixture.c1, &NoCancellation)
            .as_deref(),
        Some("4b825dc642cb6eb9a060e54bf8d69288fbee4904")
    );
    assert_eq!(
        service.resolve_parent_revision(&fixture.repo.root, &fixture.c2, &NoCancellation),
        Some(fixture.c1.clone())
    );

    // 重命名提交详情、文件级 patch 与第一父版本比较。
    commit_file(
        root,
        "old-name.txt",
        "old content\nkeep\n",
        "test: rename base",
    );
    git_ok(root, &["mv", "old-name.txt", "new-name.txt"]);
    write_file(root, "new-name.txt", "old content\nchanged\n");
    git_ok(root, &["add", "--", "new-name.txt"]);
    git_ok(root, &["commit", "-m", "feat: rename file"]);
    let rename_detail = service
        .read_commit(&fixture.repo.snapshot, "HEAD", &NoCancellation)
        .details
        .unwrap();
    let renamed_file = rename_detail
        .files
        .iter()
        .find(|file| file.relative_path == "new-name.txt")
        .unwrap();
    assert_eq!(renamed_file.kind, GitChangeKind::Renamed);
    assert_eq!(
        renamed_file.original_relative_path.as_deref(),
        Some("old-name.txt")
    );
    let rename_diff = service
        .read_commit_file_diff(
            &fixture.repo.snapshot,
            "HEAD",
            "new-name.txt",
            false,
            &NoCancellation,
        )
        .document
        .unwrap();
    assert!(rename_diff.unified_patch.unwrap().contains("new-name.txt"));

    // 待推送：无上游给出可读原因，有上游时只列出上游之后的提交。
    let no_upstream = service.read_unpushed(&fixture.repo.snapshot, 200, &NoCancellation);
    assert!(!no_upstream.is_success);
    assert_eq!(
        no_upstream.error_message.as_deref(),
        Some("当前分支没有配置上游，无法生成推送预览。")
    );
    git_ok(
        root,
        &[
            "branch",
            "--set-upstream-to=origin/main",
            &fixture.main_branch,
        ],
    );
    let unpushed = service.read_unpushed(&fixture.repo.snapshot, 200, &NoCancellation);
    assert!(unpushed.is_success, "{:?}", unpushed.error_message);
    assert_eq!(unpushed.upstream.as_deref(), Some("origin/main"));
    let commits = unpushed.commits.unwrap();
    assert!(!commits.is_empty());
    assert!(!commits.iter().any(|entry| entry.full_hash == fixture.c2));
    assert!(commits.iter().any(|entry| entry.full_hash == fixture.c4));

    // 空仓库与输出上限。
    let empty_dir = tempfile::tempdir().unwrap();
    let runtime = runtime();
    let empty_init = GitRepositoryService::new(runtime.clone())
        .unwrap()
        .initialize(&empty_dir.path().to_string_lossy(), &NoCancellation)
        .repository
        .unwrap();
    let empty_page = service.read_page(&empty_init, &GitHistoryRequest::default(), &NoCancellation);
    assert!(empty_page.is_success, "{:?}", empty_page.error_message);
    assert!(empty_page.page.unwrap().entries.is_empty());
    let capped_query = GitCommandRunner::with_limits(Duration::from_secs(30), 32);
    let capped_details = GitCommandRunner::with_limits(Duration::from_secs(30), 32);
    let capped =
        GitHistoryService::with_runners(fixture.repo.runtime.clone(), capped_query, capped_details)
            .unwrap();
    let truncated = capped.read_page(
        &fixture.repo.snapshot,
        &GitHistoryRequest::default(),
        &NoCancellation,
    );
    assert!(!truncated.is_success);
    assert!(truncated.error_message.unwrap().contains("8 MB"));
}

#[test]
fn git_history_service_handles_large_side_and_empty_commit_message_details() {
    let repo = new_repo();
    let root = Path::new(&repo.root);
    let runtime = repo.runtime.clone();
    let service = GitHistoryService::new(runtime.clone()).unwrap();
    write_file(root, "large.txt", &"x".repeat(10 * 1024 * 1024 + 1));
    git_ok(root, &["add", "--", "large.txt"]);
    git_ok(root, &["commit", "-m", "test: large"]);
    let large =
        service.read_commit_file_diff(&repo.snapshot, "HEAD", "large.txt", false, &NoCancellation);
    assert!(large.is_success, "{:?}", large.error_message);
    let document = large.document.unwrap();
    assert_eq!(document.status, GitDiffContentStatus::SideTooLarge);
    assert!(document.unified_patch.is_none());
    // 仅空格变化时忽略空白得到空补丁，不忽略时保留差异。
    write_file(root, "space.txt", "hello world\n");
    git_ok(root, &["add", "--", "space.txt"]);
    git_ok(root, &["commit", "-m", "test: space"]);
    let root_ignored =
        service.read_commit_file_diff(&repo.snapshot, "HEAD", "space.txt", true, &NoCancellation);
    assert!(root_ignored.is_success, "{:?}", root_ignored.error_message);
    assert!(root_ignored
        .document
        .unwrap()
        .unified_patch
        .unwrap()
        .contains("+hello world"));
    write_file(root, "space.txt", "hello    world\n");
    git_ok(root, &["add", "--", "space.txt"]);
    git_ok(root, &["commit", "-m", "test: whitespace change"]);
    let normal =
        service.read_commit_file_diff(&repo.snapshot, "HEAD", "space.txt", false, &NoCancellation);
    let ignored =
        service.read_commit_file_diff(&repo.snapshot, "HEAD", "space.txt", true, &NoCancellation);
    assert!(normal.is_success, "{:?}", normal.error_message);
    assert!(ignored.is_success, "{:?}", ignored.error_message);
    let normal_doc = normal.document.unwrap();
    let ignored_doc = ignored.document.unwrap();
    assert!(normal_doc
        .unified_patch
        .unwrap()
        .contains("+hello    world"));
    assert_eq!(ignored_doc.unified_patch.as_deref(), Some(""));
    assert_eq!(normal_doc.base_revision, ignored_doc.base_revision);
    assert_eq!(normal_doc.target_revision, ignored_doc.target_revision);
    write_file(root, "space.txt", "hello\tworld\n");
    // 工作区比较才读取磁盘内容；提交级比较与工作区后续变化无关。
    let compare_ignore = service.compare(
        &repo.snapshot,
        &GitComparisonRequest {
            base_revision: "HEAD".to_owned(),
            target_revision: None,
            relative_path: Some("space.txt".to_owned()),
            ignore_whitespace: true,
        },
        &NoCancellation,
    );
    assert!(
        compare_ignore.is_success,
        "{:?}",
        compare_ignore.error_message
    );
    assert!(compare_ignore
        .document
        .unwrap()
        .unified_patch
        .as_deref()
        .unwrap_or("")
        .is_empty());
    let compare_normal = service.compare(
        &repo.snapshot,
        &GitComparisonRequest {
            base_revision: "HEAD".to_owned(),
            target_revision: None,
            relative_path: Some("space.txt".to_owned()),
            ignore_whitespace: false,
        },
        &NoCancellation,
    );
    assert!(compare_normal
        .document
        .unwrap()
        .unified_patch
        .unwrap()
        .contains("+hello\tworld"));
}
