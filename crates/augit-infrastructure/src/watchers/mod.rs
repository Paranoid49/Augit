//! 工作区文件系统监听：基于 notify，在 20ms 合并窗口内吸收重复事件并输出批次。
//!
//! `.git` 元数据变化被过滤，由 Git 元数据监听器独立处理。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

use crate::files::path_util;

/// 普通文件系统观察器的合并窗口（毫秒）。
pub const MERGE_DELAY: Duration = Duration::from_millis(20);

pub type StageCallback = Arc<dyn Fn(&str) + Send + Sync>;
pub type FileChangeCallback = Arc<dyn Fn(&FileChangeBatch) + Send + Sync>;

/// 合并后的文件变化批次；路径为规范绝对路径，错误/溢出事件以空字符串占位。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeBatch {
    pub paths: Vec<String>,
}

impl FileChangeBatch {
    pub fn new(paths: Vec<String>) -> Self {
        Self { paths }
    }
}

struct Shared {
    callbacks: Mutex<Vec<FileChangeCallback>>,
    subscribers: Mutex<Vec<Sender<FileChangeBatch>>>,
    stage: Option<StageCallback>,
}

impl Shared {
    fn emit_stage(&self, stage: &str) {
        if let Some(callback) = &self.stage {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(stage)));
        }
    }

    fn broadcast(&self, batch: &FileChangeBatch) {
        let callbacks = self
            .callbacks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        for callback in callbacks {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(batch)));
        }
        let mut subscribers = self
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        subscribers.retain(|sender| sender.send(batch.clone()).is_ok());
    }
}

enum RawMessage {
    Paths(Vec<String>),
}

/// 工作区文件监听器；Drop 时停止 notify 并等待合并线程退出。
pub struct WorkspaceFileWatcher {
    root: PathBuf,
    watcher: Option<RecommendedWatcher>,
    raw_sender: Option<Sender<RawMessage>>,
    worker: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl WorkspaceFileWatcher {
    pub fn new<P: AsRef<Path>>(workspace_root: P) -> notify::Result<Self> {
        Self::build(workspace_root.as_ref(), None, Vec::new())
    }

    /// 带诊断阶段回调（`watch-received` / `watch-merged`）构造监听器。
    pub fn with_stage<P: AsRef<Path>>(
        workspace_root: P,
        stage: Option<StageCallback>,
    ) -> notify::Result<Self> {
        Self::build(workspace_root.as_ref(), stage, Vec::new())
    }

    /// 带批次回调构造监听器；也可在构造后调用 `add_callback` 或 `subscribe`。
    pub fn with_callback<P, F>(workspace_root: P, callback: F) -> notify::Result<Self>
    where
        P: AsRef<Path>,
        F: Fn(&FileChangeBatch) + Send + Sync + 'static,
    {
        Self::build(workspace_root.as_ref(), None, vec![Arc::new(callback)])
    }

    /// 同时指定诊断阶段回调与批次回调。
    pub fn with_stage_and_callback<P, F>(
        workspace_root: P,
        stage: Option<StageCallback>,
        callback: Option<F>,
    ) -> notify::Result<Self>
    where
        P: AsRef<Path>,
        F: Fn(&FileChangeBatch) + Send + Sync + 'static,
    {
        Self::build(
            workspace_root.as_ref(),
            stage,
            callback
                .into_iter()
                .map(|item| Arc::new(item) as FileChangeCallback)
                .collect(),
        )
    }

    fn build(
        workspace_root: &Path,
        stage: Option<StageCallback>,
        callbacks: Vec<FileChangeCallback>,
    ) -> notify::Result<Self> {
        if workspace_root.as_os_str().is_empty() {
            return Err(notify::Error::generic("工作区路径不能为空。"));
        }
        let root = path_util::full_path(workspace_root).map_err(notify::Error::io)?;
        let git_metadata_root = root.join(".git");
        let shared = Arc::new(Shared {
            callbacks: Mutex::new(callbacks),
            subscribers: Mutex::new(Vec::new()),
            stage,
        });
        let (raw_sender, raw_receiver) = mpsc::channel::<RawMessage>();
        let callback_sender = raw_sender.clone();
        let callback_root = root.clone();
        let callback_git = git_metadata_root.clone();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            let message = match result {
                Ok(event) => {
                    if matches!(event.kind, notify::EventKind::Access(_)) {
                        return;
                    }
                    let mut filtered: Vec<String> = Vec::new();
                    for path in event.paths {
                        let normalized = normalize_event_path(&callback_root, &path);
                        if normalized.is_empty() {
                            continue;
                        }
                        if path_util::is_within_path(&callback_git, Path::new(&normalized)) {
                            continue;
                        }
                        filtered.push(normalized);
                    }
                    if filtered.is_empty() {
                        return;
                    }
                    RawMessage::Paths(filtered)
                }
                Err(_) => RawMessage::Paths(vec![String::new()]),
            };
            let _ = callback_sender.send(message);
        })?;
        watcher.watch(&root, RecursiveMode::Recursive)?;

        let worker_shared = shared.clone();
        let worker = thread::Builder::new()
            .name("augit-workspace-watcher".to_owned())
            .spawn(move || worker_loop(raw_receiver, worker_shared))
            .map_err(notify::Error::io)?;

        Ok(Self {
            root,
            watcher: Some(watcher),
            raw_sender: Some(raw_sender),
            worker: Some(worker),
            shared,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 订阅合并后的批次；接收端丢弃后自动取消订阅。
    pub fn subscribe(&self) -> Receiver<FileChangeBatch> {
        let (sender, receiver) = mpsc::channel();
        self.shared
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(sender);
        receiver
    }

    /// 追加批次回调，可多次调用。
    pub fn add_callback<F>(&self, callback: F)
    where
        F: Fn(&FileChangeBatch) + Send + Sync + 'static,
    {
        self.shared
            .callbacks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(Arc::new(callback));
    }

    /// 事件循环是否仍在运行（测试/诊断辅助）。
    pub fn is_running(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }
}

impl Drop for WorkspaceFileWatcher {
    fn drop(&mut self) {
        // 先停止事件源与发送端，再等待合并线程退出。
        self.watcher.take();
        self.raw_sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.shared
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.shared
            .callbacks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
}

fn worker_loop(receiver: Receiver<RawMessage>, shared: Arc<Shared>) {
    let mut pending: Vec<String> = Vec::new();
    let mut deadline: Option<Instant> = None;
    let mut batch_observed = false;
    loop {
        let wait = deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_millis(100));
        match receiver.recv_timeout(wait) {
            Ok(RawMessage::Paths(paths)) => {
                let first_in_batch = !batch_observed;
                for path in paths {
                    if !pending
                        .iter()
                        .any(|existing| path_util::eq_str_ignore_case(existing, &path))
                    {
                        pending.push(path);
                    }
                }
                batch_observed = true;
                deadline = Some(Instant::now() + MERGE_DELAY);
                if first_in_batch {
                    shared.emit_stage("watch-received");
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if deadline.is_some_and(|value| Instant::now() >= value) && !pending.is_empty() {
                    let paths = std::mem::take(&mut pending);
                    deadline = None;
                    batch_observed = false;
                    shared.emit_stage("watch-merged");
                    shared.broadcast(&FileChangeBatch::new(paths));
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn normalize_event_path(root: &Path, path: &Path) -> String {
    if path.as_os_str().is_empty() {
        return String::new();
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    path_util::full_path(absolute)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}
