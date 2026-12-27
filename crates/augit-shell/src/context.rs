//! 桥接处理器的共享上下文。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use augit_infrastructure::settings::SettingsStore;

/// 宿主向网页推送事件的回调。回调实现必须自行切回 UI 线程。
pub type EventSink = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// 可跨线程共享的协作取消令牌。
#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// 等待指定时长；若期间被取消则返回 `true`。
    pub fn sleep_or_cancelled(&self, duration: Duration) -> bool {
        let step = Duration::from_millis(20);
        let mut waited = Duration::ZERO;
        while waited < duration {
            if self.is_cancelled() {
                return true;
            }
            let remain = duration - waited;
            let part = remain.min(step);
            std::thread::sleep(part);
            waited += part;
        }
        self.is_cancelled()
    }
}

/// 每个 WebView2 业务窗口共享的一份能力上下文。
#[derive(Clone)]
pub struct ServiceContext {
    pub workspace_root: PathBuf,
    pub settings_file: Option<PathBuf>,
    pub events: EventSink,
    pub updates_enabled: bool,
    pub refresh_trace_enabled: bool,
    pub web_root: PathBuf,
}

impl ServiceContext {
    pub fn settings_store(&self) -> SettingsStore {
        SettingsStore::new(self.settings_file.clone())
    }

    pub fn emit(&self, event: &str, payload: Value) {
        (self.events)(event, payload);
    }
}
