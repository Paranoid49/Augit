//! 启动阶段诊断：默认关闭，只记录阶段名与单调时钟，不参与窗口显示和启动成功判定。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// 单个阶段样本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Sample {
    pub stage: String,
    pub timestamp: i64,
}

#[derive(Debug, Default)]
struct TraceState {
    samples: Vec<Sample>,
    exported: bool,
}

/// 启动阶段记录器。目录必须是已存在的完全绝对目录，否则静默关闭。
#[derive(Debug)]
pub struct StartupStageTrace {
    origin: Instant,
    directory: Option<PathBuf>,
    state: Mutex<TraceState>,
}

impl StartupStageTrace {
    /// 最多保留的阶段样本数。
    pub const CAPACITY: usize = 32;
    /// 输出中使用的单调时钟频率（纳秒）。
    pub const FREQUENCY: i64 = 1_000_000_000;

    pub fn new(directory: Option<PathBuf>) -> Self {
        let directory = directory.filter(|candidate| {
            !candidate.as_os_str().is_empty() && candidate.is_absolute() && candidate.is_dir()
        });
        Self {
            origin: Instant::now(),
            directory,
            state: Mutex::new(TraceState::default()),
        }
    }

    /// 按 `AUGIT_STARTUP_TRACE_DIRECTORY` 创建的进程级记录器。
    pub fn current() -> &'static Self {
        static CURRENT: OnceLock<StartupStageTrace> = OnceLock::new();
        CURRENT.get_or_init(|| {
            let directory = std::env::var_os("AUGIT_STARTUP_TRACE_DIRECTORY")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from);
            Self::new(directory)
        })
    }

    /// 记录一个阶段；未配置有效目录、已导出或达到容量上限时忽略。
    pub fn record(&self, stage: &str) {
        if self.directory.is_none() {
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.exported || state.samples.len() >= Self::CAPACITY {
            return;
        }
        let elapsed = self.origin.elapsed().as_nanos().min(i64::MAX as u128) as i64;
        state.samples.push(Sample {
            stage: stage.to_owned(),
            timestamp: elapsed,
        });
    }

    pub fn snapshot(&self) -> Vec<Sample> {
        self.state
            .lock()
            .map(|state| state.samples.clone())
            .unwrap_or_default()
    }

    /// 将有序快照原子写入独立 JSON 文件；同一实例只导出一次，写入失败不改变正常启动。
    pub fn export(&self) -> Option<PathBuf> {
        let directory = self.directory.as_ref()?;
        let samples = {
            let Ok(mut state) = self.state.lock() else {
                return None;
            };
            if state.exported {
                return None;
            }
            state.exported = true;
            state.samples.clone()
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let file_name = format!("startup-{}-{:032x}.json", std::process::id(), now);
        let path = directory.join(file_name);
        let payload = ExportPayload {
            process_id: std::process::id(),
            origin_timestamp: 0,
            frequency: Self::FREQUENCY,
            samples: &samples,
            limitation: "主之前的运行时加载不在单调时钟范围内；内容就绪不等于桌面像素首帧。",
        };
        let json = serde_json::to_vec(&payload).ok()?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        let mut file = options.open(&path).ok()?;
        use std::io::Write;
        if file.write_all(&json).is_err() {
            return None;
        }
        Some(path)
    }

    /// 当前记录器是否启用了有效诊断目录。
    pub fn is_enabled(&self) -> bool {
        self.directory.is_some()
    }

    /// 诊断目录是否存在（测试与报告用）。
    pub fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportPayload<'a> {
    process_id: u32,
    origin_timestamp: i64,
    frequency: i64,
    samples: &'a [Sample],
    limitation: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_trace_records_nothing_and_does_not_export() {
        let trace = StartupStageTrace::new(None);
        trace.record("main-entry");
        assert!(trace.snapshot().is_empty());
        assert!(trace.export().is_none());
        assert!(!trace.is_enabled());
    }

    #[test]
    fn invalid_directory_disables_trace() {
        let trace = StartupStageTrace::new(Some(PathBuf::from("relative/not-absolute")));
        trace.record("main-entry");
        assert!(trace.snapshot().is_empty());
        assert!(!trace.is_enabled());
    }

    #[test]
    fn valid_trace_limits_capacity_and_exports_ordered_snapshot_once() {
        let temp = tempfile::tempdir().expect("临时目录");
        let trace = StartupStageTrace::new(Some(temp.path().to_path_buf()));
        for _ in 0..50 {
            trace.record("stage");
        }
        let snapshot = trace.snapshot();
        assert_eq!(snapshot.len(), StartupStageTrace::CAPACITY);
        let path = trace.export().expect("导出诊断");
        trace.record("late");
        assert!(trace.export().is_none());
        let files: Vec<_> = std::fs::read_dir(temp.path())
            .expect("列出目录")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(files.len(), 1);
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).expect("读取诊断")).expect("合法 JSON");
        assert_eq!(value["processId"], std::process::id());
        let mut origin = value["originTimestamp"].as_i64().expect("originTimestamp");
        for sample in value["samples"].as_array().expect("samples") {
            let timestamp = sample["Timestamp"].as_i64().expect("Timestamp");
            assert!(timestamp >= origin);
            origin = timestamp;
        }
        assert_eq!(
            value["samples"].as_array().map(Vec::len),
            Some(StartupStageTrace::CAPACITY)
        );
    }

    #[test]
    fn non_directory_path_is_disabled() {
        let file = tempfile::NamedTempFile::new().expect("临时文件");
        let trace = StartupStageTrace::new(Some(file.path().to_path_buf()));
        trace.record("stage");
        assert!(!trace.is_enabled());
        assert!(trace.snapshot().is_empty());
    }
}
