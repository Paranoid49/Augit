//! `.git` 元数据目录监听：任意变化经 50ms 去抖后合并为一次通知。

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use augit_core::git::GitRepositorySnapshot;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use super::paths::normalize_full_path;

const MERGE_DELAY: Duration = Duration::from_millis(50);

enum WatchSignal {
    FileSystem,
    Stop,
}

/// 元数据观察器；Drop 时停止后台线程并释放底层文件系统监听句柄。
pub struct GitMetadataWatcher {
    stop: Arc<AtomicBool>,
    sender: Option<Sender<WatchSignal>>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for GitMetadataWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitMetadataWatcher")
            .field("stopped", &self.stop.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl GitMetadataWatcher {
    /// 启动监听；`on_changed` 在后台线程被调用，桥接层回调需自行切回 UI 线程。
    pub fn start<F>(repository: &GitRepositorySnapshot, on_changed: F) -> Result<Self, String>
    where
        F: Fn() + Send + 'static,
    {
        Self::start_internal(repository, on_changed, |_| {})
    }

    /// 额外接收与 C# 一致的阶段名 `git-watch-received` / `git-watch-merged`。
    pub fn start_with_stage<F, S>(
        repository: &GitRepositorySnapshot,
        on_changed: F,
        on_stage: S,
    ) -> Result<Self, String>
    where
        F: Fn() + Send + 'static,
        S: Fn(&str) + Send + 'static,
    {
        Self::start_internal(repository, on_changed, on_stage)
    }

    fn start_internal<F, S>(
        repository: &GitRepositorySnapshot,
        on_changed: F,
        on_stage: S,
    ) -> Result<Self, String>
    where
        F: Fn() + Send + 'static,
        S: Fn(&str) + Send + 'static,
    {
        let mut directories: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for candidate in [
            repository.git_directory.as_deref(),
            repository.git_common_directory.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if candidate.trim().is_empty() || !Path::new(candidate).is_dir() {
                continue;
            }
            let Some(full) = normalize_full_path(candidate) else {
                continue;
            };
            if seen.insert(full.to_lowercase()) {
                directories.push(full);
            }
        }

        let (sender, receiver) = mpsc::channel::<WatchSignal>();
        let callback_sender = sender.clone();
        let mut watcher: RecommendedWatcher =
            notify::recommended_watcher(move |_event: notify::Result<notify::Event>| {
                let _ = callback_sender.send(WatchSignal::FileSystem);
            })
            .map_err(|error| format!("无法创建 Git 元数据监听器：{error}"))?;
        for directory in &directories {
            watcher
                .watch(Path::new(directory), RecursiveMode::Recursive)
                .map_err(|error| format!("无法监听 Git 元数据目录：{error}"))?;
        }

        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread = thread::Builder::new()
            .name("augit-git-metadata".to_owned())
            .spawn(move || {
                // 让 watcher 在本线程存活到监听结束，避免提前释放句柄。
                let _watcher = watcher;
                let mut pending = false;
                let mut deadline: Option<Instant> = None;
                loop {
                    if thread_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    if pending {
                        let remaining = deadline
                            .unwrap_or_else(Instant::now)
                            .saturating_duration_since(Instant::now());
                        match receiver.recv_timeout(remaining) {
                            Ok(WatchSignal::FileSystem) => {
                                // 连续事件重置去抖计时，直到 50ms 内无新事件才合并通知。
                                deadline = Some(Instant::now() + MERGE_DELAY);
                            }
                            Ok(WatchSignal::Stop) => break,
                            Err(RecvTimeoutError::Timeout) => {
                                if thread_stop.load(Ordering::SeqCst) {
                                    break;
                                }
                                pending = false;
                                deadline = None;
                                on_stage("git-watch-merged");
                                on_changed();
                            }
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match receiver.recv() {
                            Ok(WatchSignal::FileSystem) => {
                                if thread_stop.load(Ordering::SeqCst) {
                                    break;
                                }
                                pending = true;
                                deadline = Some(Instant::now() + MERGE_DELAY);
                                on_stage("git-watch-received");
                            }
                            Ok(WatchSignal::Stop) | Err(_) => break,
                        }
                    }
                }
            })
            .map_err(|error| format!("无法启动 Git 元数据监听线程：{error}"))?;

        Ok(Self {
            stop,
            sender: Some(sender),
            thread: Some(thread),
        })
    }
}

impl Drop for GitMetadataWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(WatchSignal::Stop);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
