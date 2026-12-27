//! 工作区文件监听测试：20ms 合并、同路径去重、`.git` 过滤与阶段诊断。

use std::fs;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use augit_infrastructure::watchers::WorkspaceFileWatcher;
use tempfile::tempdir;

fn budget_ms() -> u128 {
    std::env::var("AUGIT_WATCHER_BUDGET_MS")
        .ok()
        .and_then(|value| value.parse::<u128>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(500)
}

#[test]
fn external_change_is_merged_and_delivered_within_budget() {
    let temp = tempdir().unwrap();
    let watcher = WorkspaceFileWatcher::new(temp.path()).unwrap();
    let receiver = watcher.subscribe();
    let changed = temp.path().join("changed.txt");
    let started = Instant::now();
    fs::write(&changed, "变化").unwrap();
    let batch = receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("应收到工作区变化批次");
    let elapsed = started.elapsed().as_millis();
    let budget = budget_ms();
    assert!(
        elapsed <= budget,
        "文件变化通知预算 {budget}ms，实测 {elapsed}ms"
    );
    assert!(
        batch
            .paths
            .iter()
            .any(|path| path.to_lowercase() == changed.to_string_lossy().to_lowercase()),
        "批次未包含变化文件: {:?}",
        batch.paths
    );
}

#[test]
fn git_metadata_changes_do_not_enter_workspace_batches() {
    let temp = tempdir().unwrap();
    let git_directory = temp.path().join(".git");
    fs::create_dir_all(&git_directory).unwrap();
    let watcher = WorkspaceFileWatcher::new(temp.path()).unwrap();
    let receiver = watcher.subscribe();

    fs::write(git_directory.join("index"), "元数据").unwrap();
    match receiver.recv_timeout(Duration::from_millis(250)) {
        Err(mpsc::RecvTimeoutError::Timeout) => {}
        Ok(batch) => panic!(".git 变化不应触发普通文件刷新: {:?}", batch.paths),
        Err(error) => panic!("监听通道意外断开: {error}"),
    }

    let changed = temp.path().join("changed.txt");
    fs::write(&changed, "正文").unwrap();
    let batch = receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("Git 之后的普通文件变化应到达");
    assert_eq!(batch.paths.len(), 1, "{:?}", batch.paths);
    assert!(batch.paths[0].eq_ignore_ascii_case(&changed.to_string_lossy()));
}

#[test]
fn multiple_file_events_merge_and_deduplicate_paths_in_each_batch() {
    let temp = tempdir().unwrap();
    let watcher = WorkspaceFileWatcher::new(temp.path()).unwrap();
    let receiver = watcher.subscribe();
    let expected = [
        temp.path().join("a.txt"),
        temp.path().join("b.txt"),
        temp.path().join("c.txt"),
    ];

    thread::scope(|scope| {
        scope.spawn(|| {
            fs::write(&expected[0], "变化").unwrap();
            fs::write(&expected[0], "再改").unwrap();
        });
        scope.spawn(|| fs::write(&expected[1], "变化").unwrap());
        scope.spawn(|| fs::write(&expected[2], "变化").unwrap());
    });

    let first = receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("至少收到一次合并通知");
    let mut batches = vec![first];
    while let Ok(batch) = receiver.recv_timeout(Duration::from_millis(700)) {
        batches.push(batch);
    }
    let first = &batches[0];
    assert_eq!(
        first.paths.len(),
        3,
        "首批应合并三个不同路径: {:?}",
        first.paths
    );
    for path in &expected {
        assert!(
            first
                .paths
                .iter()
                .any(|item| item.eq_ignore_ascii_case(&path.to_string_lossy())),
            "缺少 {}: {:?}",
            path.display(),
            first.paths
        );
    }
    for batch in &batches {
        let mut unique = batch.paths.clone();
        unique.sort_by_key(|path| path.to_lowercase());
        unique.dedup_by_key(|path| path.to_lowercase());
        assert_eq!(
            batch.paths.len(),
            unique.len(),
            "批内不得有重复路径: {:?}",
            batch.paths
        );
    }
}

#[test]
fn stage_callback_reports_received_then_merged_once_for_batch() {
    let temp = tempdir().unwrap();
    let stages = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured = stages.clone();
    let watcher = WorkspaceFileWatcher::with_stage(
        temp.path(),
        Some(Arc::new(move |stage: &str| {
            captured.lock().unwrap().push(stage.to_owned());
        })),
    )
    .unwrap();
    let receiver = watcher.subscribe();
    let changed = temp.path().join("trace.txt");
    fs::write(&changed, "变化").unwrap();
    let _batch = receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("应收到批次");
    thread::sleep(Duration::from_millis(100));

    let recorded = stages.lock().unwrap().clone();
    assert!(!recorded.is_empty());
    assert_eq!(recorded[0], "watch-received");
    assert_eq!(recorded[recorded.len() - 1], "watch-merged");
    assert_eq!(
        recorded
            .iter()
            .filter(|stage| *stage == "watch-merged")
            .count(),
        1
    );
}

#[test]
fn callback_constructor_and_add_callback_receive_batches() {
    let temp = tempdir().unwrap();
    let (sender, receiver) = mpsc::channel();
    let watcher = WorkspaceFileWatcher::with_callback(temp.path(), move |batch| {
        let _ = sender.send(batch.paths.clone());
    })
    .unwrap();
    let extra = Arc::new(Mutex::new(Vec::<String>::new()));
    let extra_capture = extra.clone();
    watcher.add_callback(move |batch| {
        extra_capture
            .lock()
            .unwrap()
            .extend(batch.paths.iter().cloned());
    });
    let changed = temp.path().join("callback.txt");
    fs::write(&changed, "变化").unwrap();
    let paths = receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("回调应收到批次");
    assert!(paths
        .iter()
        .any(|path| path.eq_ignore_ascii_case(&changed.to_string_lossy())));
    thread::sleep(Duration::from_millis(50));
    assert!(extra
        .lock()
        .unwrap()
        .iter()
        .any(|path| path.eq_ignore_ascii_case(&changed.to_string_lossy())));
}
