//! 工作区、文档、搜索与系统互操作处理器。
//!
//! 对外保持 C# `ShellBridge` 的工作区投影契约（字段名、类型、失败形态和中文提示）；
//! 路径、文档、监听、搜索与系统互操作复用 `augit-core` / `augit-infrastructure` 的现有实现。

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};

use augit_core::documents::{
    DocumentKind, DocumentLineEndings, DocumentReadStatus, JsonDisplayFormatter,
};
use augit_core::files::WorkspacePathRules;
use augit_core::search::SearchOptions;
use augit_infrastructure::documents::{image_mime, DocumentReadData, ReadOnlyDocumentService};
use augit_infrastructure::files::{path_util, SafeLocalPathResolver, WorkspaceDirectoryService};
use augit_infrastructure::interop::{
    ClipboardText, ExternalLaunchResult, ExternalProgramLauncher, WorkspaceWindowRegistry,
};
use augit_infrastructure::search::{locate_rg, RipgrepSearchService};
use augit_infrastructure::watchers::{FileChangeBatch, StageCallback, WorkspaceFileWatcher};

use crate::bridge::{param_bool, param_i64, param_str, BridgeError, BridgeHandler};
use crate::context::{CancelToken, EventSink, ServiceContext};

const JSON_INPUT_LIMIT: usize = 5 * 1024 * 1024;
const REFRESH_TRACE_CAPACITY: usize = 256;

/// C# 的 `PayloadOptions.DefaultIgnoreCondition = WhenWritingNull`：对象里的空值不落到 JSON。
/// 数组元素保持原样（嵌套对象同样递归清理）。
fn clean_json(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key, clean_json(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(clean_json).collect()),
        other => other,
    }
}

/// 与 Windows `Path.GetFileName` 一致：按两种分隔符取最后一段，结尾分隔符得到空串。
fn file_name_of(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or("").to_owned()
}

fn workspace_name_of(root: &str) -> String {
    file_name_of(root.trim_end_matches(['\\', '/']))
}

/// C# `DescribeLineEndings` 的界面文案；`Unknown` 映射为空串，字段仍然存在。
fn describe_line_endings(endings: DocumentLineEndings) -> &'static str {
    match endings {
        DocumentLineEndings::Lf => "LF",
        DocumentLineEndings::CrLf => "CRLF",
        DocumentLineEndings::Cr => "CR",
        DocumentLineEndings::Mixed => "混合换行",
        DocumentLineEndings::None => "无换行",
        DocumentLineEndings::Unknown => "",
    }
}

fn map_access_error() -> BridgeError {
    BridgeError::validation("无法访问文件或目录，请检查权限或占用情况。")
}

/// 搜索请求登记表：网页 `requestId` → 本次搜索的协作取消令牌。
struct SearchRegistry {
    tokens: Mutex<HashMap<i64, Arc<CancelToken>>>,
}

impl SearchRegistry {
    fn new() -> Self {
        Self {
            tokens: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i64, Arc<CancelToken>>> {
        self.tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn register(&self, request_id: i64) -> Option<Arc<CancelToken>> {
        if request_id <= 0 {
            return None;
        }
        let token = Arc::new(CancelToken::new());
        // 同一 requestId 重试：先替换登记，再在锁外取消旧令牌，旧请求的收尾不会删掉新登记。
        let stale = self.lock().insert(request_id, Arc::clone(&token));
        if let Some(stale) = stale {
            stale.cancel();
        }
        Some(token)
    }

    fn unregister(&self, request_id: i64, token: &Arc<CancelToken>) {
        if request_id <= 0 {
            return;
        }
        let mut tokens = self.lock();
        if tokens
            .get(&request_id)
            .is_some_and(|current| Arc::ptr_eq(current, token))
        {
            tokens.remove(&request_id);
        }
    }

    fn cancel(&self, request_id: i64) -> bool {
        if request_id <= 0 {
            return false;
        }
        let token = self.lock().get(&request_id).map(Arc::clone);
        let Some(token) = token else {
            return false;
        };
        token.cancel();
        true
    }
}

/// 保证搜索请求无论正常返回还是 panic 都注销自己的登记。
struct SearchRegistration {
    registry: Arc<SearchRegistry>,
    request_id: i64,
    token: Option<Arc<CancelToken>>,
}

impl SearchRegistration {
    fn token(&self) -> Option<&Arc<CancelToken>> {
        self.token.as_ref()
    }
}

impl Drop for SearchRegistration {
    fn drop(&mut self) {
        if let Some(token) = &self.token {
            self.registry.unregister(self.request_id, token);
        }
    }
}

/// 文件监听累积的待处理批次；读取即消费，推送与读取共用同一批次。
struct ChangeState {
    pending: Mutex<Vec<String>>,
    events: EventSink,
    trace: Option<Arc<RefreshTrace>>,
}

impl ChangeState {
    fn new(events: EventSink, trace: Option<Arc<RefreshTrace>>) -> Self {
        Self {
            pending: Mutex::new(Vec::new()),
            events,
            trace,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn on_files_changed(&self, paths: &[String]) {
        let batch = {
            let mut pending = self.lock();
            for path in paths {
                if !pending
                    .iter()
                    .any(|existing| path_util::eq_str_ignore_case(existing, path))
                {
                    pending.push(path.clone());
                }
            }
            pending.clone()
        };
        if let Some(trace) = &self.trace {
            trace.record("bridge-notify", Some(format!("files={}", batch.len())));
        }
        // 主动推送整个待处理批次；读取入口随后返回同一批次，两者幂等。
        (self.events)(
            "workspace-changed",
            json!({ "files": batch, "gitMetadata": false }),
        );
    }

    fn drain(&self) -> Vec<String> {
        std::mem::take(&mut *self.lock())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RefreshSample {
    stage: String,
    detail: Option<String>,
    timestamp: i64,
    utc_ticks: u64,
    thread: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RefreshExport<'a> {
    process_id: u32,
    origin_timestamp: i64,
    utc: DateTime<Utc>,
    frequency: i64,
    samples: &'a [RefreshSample],
    limitation: &'static str,
}

/// 外部刷新阶段诊断：默认关闭，只记录阶段名与时间戳，不保存文档正文。
struct RefreshTrace {
    enabled: bool,
    directory: Option<PathBuf>,
    id: String,
    origin: Instant,
    utc: DateTime<Utc>,
    samples: Mutex<Vec<RefreshSample>>,
    exported: AtomicBool,
}

fn refresh_trace_directory_from_env() -> Option<PathBuf> {
    std::env::var_os("AUGIT_REFRESH_TRACE_DIRECTORY")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_dir())
}

impl RefreshTrace {
    fn new(enabled: bool) -> Self {
        let directory = enabled.then(refresh_trace_directory_from_env).flatten();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            enabled,
            directory,
            id: format!("{:032x}", now ^ (std::process::id() as u128)),
            origin: Instant::now(),
            utc: Utc::now(),
            samples: Mutex::new(Vec::new()),
            exported: AtomicBool::new(false),
        }
    }

    fn record(&self, stage: &str, detail: Option<String>) {
        if !self.enabled || self.exported.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut samples) = self.samples.lock() else {
            return;
        };
        if samples.len() >= REFRESH_TRACE_CAPACITY {
            return;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::thread::current().id().hash(&mut hasher);
        let utc_ticks = Utc::now().timestamp_nanos_opt().unwrap_or(0).max(0) as u64;
        samples.push(RefreshSample {
            stage: stage.to_owned(),
            detail,
            timestamp: self.origin.elapsed().as_nanos().min(i64::MAX as u128) as i64,
            utc_ticks,
            thread: hasher.finish(),
        });
    }

    /// 窗口销毁时同步导出一次；目录不可用、已导出或写入失败都不影响正常关闭。
    fn export(&self) {
        if !self.enabled || self.exported.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(directory) = &self.directory else {
            return;
        };
        let samples = self
            .samples
            .lock()
            .map(|samples| samples.clone())
            .unwrap_or_default();
        let path = directory.join(format!("refresh-{}-{}.json", std::process::id(), self.id));
        let payload = RefreshExport {
            process_id: std::process::id(),
            origin_timestamp: 0,
            utc: self.utc,
            frequency: 1_000_000_000,
            samples: &samples,
            limitation: "宿主阶段与网页回调不等于桌面最终呈现；可见首内容仍以同轮屏幕采集帧为准。",
        };
        let Ok(bytes) = serde_json::to_vec(&payload) else {
            return;
        };
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            use std::io::Write;
            let _ = file.write_all(&bytes);
        }
    }
}

/// 「打开工作区」决策（与 C# `WorkspaceOpener.Open` 四种结果一致）。
fn open_workspace_with<FActivate, FLaunch>(
    current_root: &str,
    requested_path: &str,
    try_activate: FActivate,
    launch: FLaunch,
) -> (&'static str, Option<String>)
where
    FActivate: FnOnce(&Path) -> bool,
    FLaunch: FnOnce(&Path) -> bool,
{
    let validation = WorkspaceDirectoryService::validate_root(requested_path);
    if !validation.is_valid {
        return (
            "invalid",
            Some("目录不存在或不是可访问的本地目录。".to_owned()),
        );
    }
    let full = validation
        .full_path
        .unwrap_or_else(|| requested_path.to_owned());
    if path_util::eq_str_ignore_case(
        full.trim_end_matches(['\\', '/']),
        current_root.trim_end_matches(['\\', '/']),
    ) {
        return ("current", None);
    }
    if try_activate(Path::new(&full)) {
        return ("activated", None);
    }
    if launch(Path::new(&full)) {
        return ("launched", None);
    }
    ("invalid", Some("无法为该目录启动新窗口。".to_owned()))
}

/// 「选择目录…」决策（与 C# `WorkspacePicker.Pick` 一致）：取消不做任何事，无效目录给原因。
fn pick_workspace_with<FDialog>(dialog: FDialog) -> Value
where
    FDialog: FnOnce(&str) -> Option<String>,
{
    let picked = dialog("Select Workspace Directory");
    let Some(picked_path) = picked.filter(|path| !path.trim().is_empty()) else {
        return clean_json(json!({
            "available": true,
            "picked": false,
            "path": Value::Null,
            "reason": Value::Null,
        }));
    };
    let validation = WorkspaceDirectoryService::validate_root(&picked_path);
    if !validation.is_valid {
        return clean_json(json!({
            "available": true,
            "picked": false,
            "path": Value::Null,
            "reason": "The selected directory does not exist or is not an accessible local directory.",
        }));
    }
    let normalized = validation
        .full_path
        .unwrap_or(picked_path)
        .trim_end_matches(['\\', '/'])
        .to_owned();
    clean_json(json!({
        "available": true,
        "picked": true,
        "path": normalized,
        "reason": Value::Null,
    }))
}

/// 用系统 `IFileOpenDialog`（`FOS_PICKFOLDERS`）选择目录；取消、失败均返回 `None`。
#[cfg(windows)]
fn pick_folder_dialog(title: &str) -> Option<String> {
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };

    let initialized =
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if initialized.is_ok() {
        let result = pick_folder_in_com(title);
        unsafe { CoUninitialize() };
        return result;
    }
    if initialized == RPC_E_CHANGED_MODE {
        // 调用线程已处于另一种 COM 单元：新开 STA 线程显示对话框，避免接口封送失败。
        let owned_title = title.to_owned();
        return std::thread::spawn(move || pick_folder_in_sta(&owned_title))
            .join()
            .ok()
            .flatten();
    }
    None
}

#[cfg(windows)]
fn pick_folder_in_sta(title: &str) -> Option<String> {
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    let initialized =
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if !initialized.is_ok() {
        return None;
    }
    let result = pick_folder_in_com(title);
    unsafe { CoUninitialize() };
    result
}

#[cfg(windows)]
fn pick_folder_in_com(title: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST,
        FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let options = unsafe { dialog.GetOptions() }.ok()?;
    unsafe {
        dialog
            .SetOptions(
                options
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_NOCHANGEDIR,
            )
            .ok()?;
    }
    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        dialog.SetTitle(PCWSTR(title_wide.as_ptr())).ok()?;
    }
    let owner = unsafe { GetForegroundWindow() };
    let owner = if owner.0.is_null() { None } else { Some(owner) };
    // 用户取消或对话框失败都按“未选到目录”处理；界面保持原状。
    unsafe { dialog.Show(owner) }.ok()?;
    let item = unsafe { dialog.GetResult() }.ok()?;
    let display = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    let path = unsafe { display.to_string() }.ok();
    unsafe {
        CoTaskMemFree(Some(display.0 as *const std::ffi::c_void));
    }
    path
}

#[cfg(not(windows))]
fn pick_folder_dialog(_title: &str) -> Option<String> {
    None
}

/// 默认随包 `tools\rg.exe`；基础设施的定位入口在开发布局下也可找到 `PATH` 中的 rg。
fn default_ripgrep_path() -> PathBuf {
    if let Some(path) = locate_rg() {
        return path;
    }
    std::env::current_exe()
        .ok()
        .and_then(|executable| executable.parent().map(Path::to_path_buf))
        .unwrap_or_default()
        .join("tools")
        .join("rg.exe")
}

pub struct WorkspaceHandler {
    context: ServiceContext,
    root: PathBuf,
    root_text: String,
    workspace_name: String,
    searches: Arc<SearchRegistry>,
    changes: Arc<ChangeState>,
    watcher: Mutex<Option<WorkspaceFileWatcher>>,
    ripgrep_path: PathBuf,
    refresh_trace: Option<Arc<RefreshTrace>>,
}

impl WorkspaceHandler {
    pub fn new(context: ServiceContext) -> Self {
        Self::build(context, default_ripgrep_path())
    }

    /// 指定 ripgrep 可执行文件，供嵌入环境和自动化测试注入固定版本。
    pub fn with_ripgrep_path(context: ServiceContext, ripgrep_path: impl Into<PathBuf>) -> Self {
        Self::build(context, ripgrep_path.into())
    }

    fn build(context: ServiceContext, ripgrep_path: PathBuf) -> Self {
        let root = path_util::full_path(&context.workspace_root)
            .unwrap_or_else(|_| context.workspace_root.clone());
        let root_text = root.to_string_lossy().into_owned();
        let workspace_name = workspace_name_of(&root_text);
        let trace_enabled =
            context.refresh_trace_enabled || refresh_trace_directory_from_env().is_some();
        let refresh_trace = trace_enabled.then(|| Arc::new(RefreshTrace::new(true)));
        let changes = Arc::new(ChangeState::new(
            Arc::clone(&context.events),
            refresh_trace.clone(),
        ));
        Self {
            context,
            root,
            root_text,
            workspace_name,
            searches: Arc::new(SearchRegistry::new()),
            changes,
            watcher: Mutex::new(None),
            ripgrep_path,
            refresh_trace,
        }
    }

    /// 与 C# `Path.Combine(root, relative)` + 越界检查一致：工作区内的绝对路径也按候选路径处理，
    /// 绝对越界路径与 `..` 越界一律拒绝。
    fn resolve_workspace_candidate(&self, relative: &str) -> Option<String> {
        if let Some(normalized) = WorkspacePathRules::normalize_path(relative) {
            if WorkspacePathRules::is_within(&self.root_text, &normalized) {
                return Some(normalized);
            }
        }
        WorkspacePathRules::resolve_relative(&self.root_text, relative)
    }

    fn resolve_inside_workspace(&self, relative: &str) -> Result<String, String> {
        self.resolve_workspace_candidate(relative)
            .ok_or_else(|| format!("路径越出工作区：{relative}"))
    }

    fn workspace_info(&self) -> Value {
        let validation = WorkspaceDirectoryService::validate_root(&self.root);
        clean_json(json!({
            "root": self.root_text,
            "name": self.workspace_name,
            "valid": validation.is_valid,
            "error": validation.error_message,
            "refreshTrace": self.context.refresh_trace_enabled
                || self
                    .refresh_trace
                    .as_ref()
                    .is_some_and(|trace| trace.enabled),
        }))
    }

    fn list_directory(&self, params: &Value) -> Result<Value, BridgeError> {
        let relative = param_str(params, "path").unwrap_or("").to_owned();
        let full = self
            .resolve_inside_workspace(&relative)
            .map_err(BridgeError::validation)?;
        if !Path::new(&full).is_dir() {
            return Ok(clean_json(json!({
                "path": relative,
                "available": false,
                "reason": "目录不存在或无法访问，请确认工作区仍然存在。",
                "entries": [],
            })));
        }
        let entries =
            WorkspaceDirectoryService::enumerate_children(&full).map_err(|_| map_access_error())?;
        let entries: Vec<Value> = entries
            .into_iter()
            .map(|entry| {
                let relative_path =
                    WorkspacePathRules::to_relative(&self.root_text, &entry.full_path)
                        .unwrap_or_else(|| entry.full_path.replace('\\', "/"));
                json!({
                    "name": entry.name,
                    "path": relative_path,
                    "isDirectory": entry.is_directory,
                    "canExpand": entry.can_expand,
                    "isReparsePoint": entry.is_reparse_point,
                })
            })
            .collect();
        Ok(json!({
            "available": true,
            "path": relative,
            "entries": entries,
        }))
    }

    fn read_document(&self, params: &Value) -> Result<Value, BridgeError> {
        let relative = param_str(params, "path")
            .ok_or_else(|| BridgeError::validation("document/read 需要 path 参数。"))?
            .to_owned();
        let full = self
            .resolve_inside_workspace(&relative)
            .map_err(BridgeError::validation)?;
        let DocumentReadData {
            result, data_url, ..
        } = ReadOnlyDocumentService::read_with_data(&self.root, Path::new(&full));

        // 只有真正解码成功的图片才附带 data URL；失败状态不返回 dataUrl。
        let data_url = if result.status == DocumentReadStatus::ImageReady {
            let resolved = data_url.or_else(|| {
                std::fs::read(&full).ok().map(|bytes| {
                    format!(
                        "data:{};base64,{}",
                        image_mime(result.classification.kind),
                        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes)
                    )
                })
            });
            // 与 C# 的 `File.ReadAllBytesAsync` 一致：状态是 ImageReady 却没有可读字节时
            // 走桥接的文件访问失败，而不是留下一个没有 src 的图片状态。
            Some(resolved.ok_or_else(map_access_error)?)
        } else {
            None
        };

        let is_text_view = matches!(
            result.status,
            DocumentReadStatus::TextReady | DocumentReadStatus::TextPreview
        );
        let encoding = is_text_view.then(|| result.classification.encoding_name().to_owned());
        let line_endings =
            is_text_view.then(|| describe_line_endings(result.line_endings).to_owned());

        let mut formatted: Option<String> = None;
        let mut json_error: Option<Value> = None;
        if result.status == DocumentReadStatus::TextReady
            && result.classification.kind == DocumentKind::Json
        {
            if let Some(json_text) = result.text.as_deref() {
                let display = JsonDisplayFormatter::format(json_text);
                if display.is_valid {
                    formatted = Some(display.display_text);
                } else if let (Some(line), Some(column)) =
                    (display.error_line, display.error_column)
                {
                    json_error = Some(json!({ "line": line, "column": column }));
                }
            }
        }

        Ok(clean_json(json!({
            "path": relative,
            "name": file_name_of(&relative),
            "fullPath": result.resolved_path,
            "workspaceName": self.workspace_name,
            "status": result.status.as_str(),
            "kind": result.classification.kind.as_str(),
            "typeName": result.classification.type_name,
            "fileSize": result.file_size,
            "text": result.text,
            "pixelWidth": result.pixel_width,
            "pixelHeight": result.pixel_height,
            "message": result.message,
            "previewBytes": result.preview_bytes,
            "encoding": encoding,
            "lineEndings": line_endings,
            "dataUrl": data_url,
            "formatted": formatted,
            "jsonError": json_error,
        })))
    }

    fn format_json(&self, params: &Value) -> Result<Value, BridgeError> {
        let text = param_str(params, "text")
            .ok_or_else(|| BridgeError::validation("JSON 输入不能为空。"))?;
        if text.len() > JSON_INPUT_LIMIT {
            return Err(BridgeError::validation("JSON 输入不能超过 5 MB。"));
        }
        let display = JsonDisplayFormatter::format(text);
        let (formatted, error_line, error_column) = if display.is_valid {
            (Some(display.display_text), None, None)
        } else {
            (None, display.error_line, display.error_column)
        };
        Ok(clean_json(json!({
            "valid": display.is_valid,
            "formatted": formatted,
            "errorLine": error_line,
            "errorColumn": error_column,
        })))
    }

    fn record_refresh_applied(&self, params: &Value) -> Value {
        let stage = param_str(params, "stage");
        let Some(trace) = self.refresh_trace.as_ref().filter(|trace| trace.enabled) else {
            return json!({ "recorded": false });
        };
        if !matches!(stage, Some("applied" | "painted")) {
            return json!({ "recorded": false });
        }
        trace.record(
            &format!("page-{}", stage.unwrap_or_default()),
            param_str(params, "path").map(ToOwned::to_owned),
        );
        json!({ "recorded": true })
    }

    fn record_refresh_mark(&self, params: &Value) -> Value {
        let Some(trace) = self.refresh_trace.as_ref().filter(|trace| trace.enabled) else {
            return json!({ "recorded": false });
        };
        trace.record(
            "harness-mark",
            param_str(params, "epochMs").map(ToOwned::to_owned),
        );
        json!({ "recorded": true })
    }

    fn register_search(&self, request_id: i64) -> SearchRegistration {
        SearchRegistration {
            registry: Arc::clone(&self.searches),
            request_id,
            token: self.searches.register(request_id),
        }
    }

    fn search_files(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let query = param_str(params, "query").unwrap_or("").to_owned();
        let request_id = param_i64(params, "requestId").unwrap_or(0);
        let registration = self.register_search(request_id);
        let request_token = registration.token().cloned();
        let fallback = cancel.clone();
        let cancelled = || {
            request_token
                .as_ref()
                .map_or_else(|| fallback.is_cancelled(), |token| token.is_cancelled())
        };
        let service = RipgrepSearchService::new(&self.ripgrep_path);
        let result = service.search_files_with_status(&self.root, &query, &cancelled);
        let matches: Vec<Value> = result
            .matches
            .iter()
            .map(|item| {
                let (name, directory) = split_relative_path(&item.relative_path);
                json!({
                    "path": item.relative_path,
                    "name": name,
                    "directory": directory,
                })
            })
            .collect();
        Ok(clean_json(json!({
            "available": true,
            "timedOut": result.is_timed_out,
            "cancelled": result.is_cancelled,
            "notice": result.notice(),
            "matches": matches,
        })))
    }

    fn search_text(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let query = param_str(params, "query").unwrap_or("").to_owned();
        let mut options = SearchOptions::new(query);
        options.match_case = param_bool(params, "matchCase").unwrap_or(false);
        options.match_whole_word = param_bool(params, "matchWholeWord").unwrap_or(false);
        options.use_regular_expression =
            param_bool(params, "useRegularExpression").unwrap_or(false);
        options.include_ignored_files = param_bool(params, "includeIgnoredFiles").unwrap_or(false);
        let offset = param_i64(params, "offset").unwrap_or(0).max(0);
        options.skip_results = usize::try_from(offset).unwrap_or(usize::MAX);
        let maximum = SearchOptions::MAXIMUM_TEXT_RESULTS as i64;
        options.maximum_results = param_i64(params, "limit")
            .unwrap_or(maximum)
            .clamp(1, maximum) as usize;

        let request_id = param_i64(params, "requestId").unwrap_or(0);
        let registration = self.register_search(request_id);
        let request_token = registration.token().cloned();
        let fallback = cancel.clone();
        let cancelled = || {
            request_token
                .as_ref()
                .map_or_else(|| fallback.is_cancelled(), |token| token.is_cancelled())
        };
        let service = RipgrepSearchService::new(&self.ripgrep_path);
        let result = service.search_text(&self.root, &options, &cancelled);
        let matches: Vec<Value> = result
            .matches
            .iter()
            .map(|item| {
                let (name, directory) = split_relative_path(&item.relative_path);
                json!({
                    "path": item.relative_path,
                    "name": name,
                    "directory": directory,
                    "line": item.line_number,
                    "column": item.column_number,
                    "text": item.line_text,
                })
            })
            .collect();
        Ok(clean_json(json!({
            "available": true,
            "truncated": result.is_truncated,
            "timedOut": result.is_timed_out,
            "cancelled": result.is_cancelled,
            "notice": result.notice(),
            "matches": matches,
        })))
    }

    fn cancel_search(&self, params: &Value) -> Value {
        let request_id = param_i64(params, "requestId").unwrap_or(0);
        json!({ "cancelled": self.searches.cancel(request_id) })
    }

    fn ensure_watcher(&self) {
        let mut watcher = self
            .watcher
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if watcher.is_some() {
            return;
        }
        let weak_changes = Arc::downgrade(&self.changes);
        let callback = move |batch: &FileChangeBatch| {
            if let Some(changes) = weak_changes.upgrade() {
                changes.on_files_changed(&batch.paths);
            }
        };
        let stage_callback: Option<StageCallback> = self
            .refresh_trace
            .as_ref()
            .filter(|trace| trace.enabled)
            .map(|trace| {
                let trace = Arc::clone(trace);
                Arc::new(move |stage: &str| trace.record(stage, None)) as StageCallback
            });
        match WorkspaceFileWatcher::with_stage_and_callback(
            &self.root,
            stage_callback,
            Some(callback),
        ) {
            Ok(created) => *watcher = Some(created),
            // 监听不可用不影响其它功能：界面只是不会自动刷新，不在读取入口抛异常。
            Err(_) => {}
        }
    }

    fn read_workspace_changes(&self) -> Value {
        self.ensure_watcher();
        let files = self.changes.drain();
        json!({
            "available": true,
            "files": files,
            "gitMetadata": false,
        })
    }

    fn open_workspace(&self, params: &Value) -> Result<Value, BridgeError> {
        let path = param_str(params, "path")
            .ok_or_else(|| BridgeError::validation("workspace/open 需要 path 参数。"))?;
        let (outcome, reason) = open_workspace_with(
            &self.root_text,
            path,
            |target| WorkspaceWindowRegistry::try_activate(target),
            |target| {
                let Ok(executable) = std::env::current_exe() else {
                    return false;
                };
                ExternalProgramLauncher::open_augit_workspace(&executable, target).is_success
            },
        );
        Ok(clean_json(json!({
            "available": true,
            "opened": outcome,
            "reason": reason,
        })))
    }

    fn pick_workspace(&self) -> Value {
        pick_workspace_with(pick_folder_dialog)
    }

    fn launch_external(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        if cancel.is_cancelled() {
            return Err(BridgeError::internal("OperationCanceledException"));
        }
        let action = param_str(params, "action")
            .ok_or_else(|| BridgeError::validation("external/launch 需要 action 参数。"))?;
        let relative = param_str(params, "path")
            .ok_or_else(|| BridgeError::validation("external/launch 需要 path 参数。"))?;
        let missing = || {
            clean_json(json!({
                "launched": false,
                "reason": "只能打开当前工作区内已存在的路径。",
            }))
        };
        let Some(candidate) = self.resolve_workspace_candidate(relative) else {
            return Ok(missing());
        };
        let Some(full_path) =
            SafeLocalPathResolver::resolve_within_workspace(&self.root_text, &candidate)
        else {
            return Ok(missing());
        };
        let target = Path::new(&full_path);
        let result: ExternalLaunchResult = match action {
            "open" => ExternalProgramLauncher::open_with_default_application(target),
            "augit" => match std::env::current_exe() {
                Ok(executable) => {
                    ExternalProgramLauncher::open_augit_workspace(&executable, target)
                }
                Err(_) => ExternalLaunchResult::failure("无法确定当前程序路径。"),
            },
            "reveal" => ExternalProgramLauncher::reveal_in_explorer(target),
            "terminal" => ExternalProgramLauncher::open_external_terminal(target),
            _ => ExternalLaunchResult::failure("不支持的外部打开方式。"),
        };
        Ok(clean_json(json!({
            "launched": result.is_success,
            "reason": result.error_message,
        })))
    }

    fn write_clipboard(&self, params: &Value) -> Value {
        let text = param_str(params, "text").unwrap_or("");
        let result = ClipboardText::try_set_text(text);
        clean_json(json!({
            "copied": result.is_success,
            "reason": result.error_message,
        }))
    }
}

impl Drop for WorkspaceHandler {
    fn drop(&mut self) {
        if let Some(trace) = &self.refresh_trace {
            trace.export();
        }
    }
}

impl BridgeHandler for WorkspaceHandler {
    fn handle(
        &self,
        method: &str,
        params: &Value,
        cancel: &CancelToken,
    ) -> Option<Result<Value, BridgeError>> {
        let result = match method {
            "workspace/info" => Ok(self.workspace_info()),
            "workspace/list" => self.list_directory(params),
            "workspace/changes" => Ok(self.read_workspace_changes()),
            "workspace/open" => self.open_workspace(params),
            "workspace/pick" => Ok(self.pick_workspace()),
            "document/read" => self.read_document(params),
            "audit/refresh-applied" => Ok(self.record_refresh_applied(params)),
            "audit/refresh-mark" => Ok(self.record_refresh_mark(params)),
            "search/files" => self.search_files(params, cancel),
            "search/text" => self.search_text(params, cancel),
            "search/cancel" => Ok(self.cancel_search(params)),
            "external/launch" => self.launch_external(params, cancel),
            "clipboard/write" => Ok(self.write_clipboard(params)),
            "json/format" => self.format_json(params),
            _ => return None,
        };
        Some(result)
    }
}

/// C# `Path.GetFileName` / `Path.GetDirectoryName` 对相对路径的映射；目录统一用 `/`。
fn split_relative_path(relative: &str) -> (String, String) {
    let normalized = relative.replace('\\', "/");
    match normalized.rsplit_once('/') {
        Some((directory, name)) => (name.to_owned(), directory.to_owned()),
        None => (normalized, String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> tempfile::TempDir {
        tempfile::tempdir().expect("临时目录")
    }

    #[test]
    fn bridge_workspace_opener_matches_csharp_outcomes() {
        let temporary = temp_dir();
        let current = temporary.path().join("current");
        let other = temporary.path().join("other");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let current_text = current.to_string_lossy().into_owned();
        let other_text = other.to_string_lossy().into_owned();

        let mut activated = false;
        let mut launched = false;
        let (outcome, reason) = open_workspace_with(
            &current_text,
            &current_text,
            |_| {
                activated = true;
                true
            },
            |_| {
                launched = true;
                true
            },
        );
        assert_eq!(outcome, "current");
        assert!(reason.is_none());
        assert!(!activated && !launched);

        let (outcome, reason) = open_workspace_with(
            &current_text,
            &other_text,
            |target| target == other,
            |_| panic!("已激活的目录不得再启动新窗口"),
        );
        assert_eq!(outcome, "activated");
        assert!(reason.is_none());

        let (outcome, reason) = open_workspace_with(
            &current_text,
            &other_text,
            |_| false,
            |target| target == other,
        );
        assert_eq!(outcome, "launched");
        assert!(reason.is_none());

        let (outcome, reason) =
            open_workspace_with(&current_text, &other_text, |_| false, |_| false);
        assert_eq!(outcome, "invalid");
        assert_eq!(reason.as_deref(), Some("无法为该目录启动新窗口。"));

        let missing = temporary.path().join("missing");
        let (outcome, reason) = open_workspace_with(
            &current_text,
            &missing.to_string_lossy(),
            |_| panic!("无效目录不得触发激活"),
            |_| panic!("无效目录不得触发启动"),
        );
        assert_eq!(outcome, "invalid");
        assert_eq!(
            reason.as_deref(),
            Some("目录不存在或不是可访问的本地目录。")
        );
    }

    #[test]
    fn bridge_workspace_picker_maps_cancel_invalid_and_picked_decisions() {
        assert_eq!(
            pick_workspace_with(|title| {
                assert_eq!(title, "Select Workspace Directory");
                None
            }),
            json!({"available": true, "picked": false})
        );
        assert_eq!(
            pick_workspace_with(|_| Some("   ".to_owned())),
            json!({"available": true, "picked": false})
        );

        let temporary = temp_dir();
        let missing = temporary.path().join("gone").to_string_lossy().into_owned();
        assert_eq!(
            pick_workspace_with(|_| Some(missing)),
            json!({
                "available": true,
                "picked": false,
                "reason": "The selected directory does not exist or is not an accessible local directory."
            })
        );

        let chosen = temporary.path().to_path_buf();
        let with_separator = format!("{}\\", chosen.to_string_lossy());
        let expected = path_util::full_path(&chosen)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            pick_workspace_with(|_| Some(with_separator)),
            json!({"available": true, "picked": true, "path": expected})
        );
    }

    #[test]
    fn bridge_workspace_search_registry_isolates_request_ids_and_stale_cleanup() {
        let registry = SearchRegistry::new();
        let first = registry.register(7).expect("登记首个请求");
        let second = registry.register(8).expect("登记并行请求");
        assert!(!first.is_cancelled());
        assert!(!second.is_cancelled());

        // 同 requestId 重试会取消旧请求；旧请求收尾不得移除新请求。
        let replacement = registry.register(7).expect("替换登记");
        assert!(first.is_cancelled());
        assert!(!replacement.is_cancelled());
        registry.unregister(7, &first);
        assert!(registry.cancel(7), "新登记必须仍在表中");
        assert!(replacement.is_cancelled());
        assert!(!second.is_cancelled());
        registry.unregister(7, &replacement);
        assert!(!registry.cancel(7));
        assert!(registry.cancel(8));
        assert!(second.is_cancelled());
        assert!(!registry.cancel(-1));
        assert!(!registry.cancel(0));
        assert!(registry.register(0).is_none());
    }

    #[test]
    fn bridge_workspace_relative_path_split_uses_forward_slash_directory() {
        assert_eq!(
            split_relative_path("src/main.rs"),
            ("main.rs".to_owned(), "src".to_owned())
        );
        assert_eq!(
            split_relative_path("src\\nested\\main.rs"),
            ("main.rs".to_owned(), "src/nested".to_owned())
        );
        assert_eq!(
            split_relative_path("main.rs"),
            ("main.rs".to_owned(), String::new())
        );
    }

    #[test]
    fn bridge_workspace_refresh_trace_exports_filtered_stages_once() {
        let temporary = temp_dir();
        let workspace = temporary.path().join("workspace");
        let trace_dir = temporary.path().join("trace");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&trace_dir).unwrap();
        // 该环境变量进程级唯一；测试只在本进程设置一次并在结束前恢复。
        let previous = std::env::var_os("AUGIT_REFRESH_TRACE_DIRECTORY");
        std::env::set_var("AUGIT_REFRESH_TRACE_DIRECTORY", &trace_dir);

        let trace = Arc::new(RefreshTrace::new(true));
        trace.record("page-applied", Some("a.txt".to_owned()));
        trace.record("page-painted", None);
        trace.record("watch-merged", None);
        trace.export();
        trace.export();
        assert!(trace.samples.lock().unwrap().len() == 3);

        match previous {
            Some(value) => std::env::set_var("AUGIT_REFRESH_TRACE_DIRECTORY", value),
            None => std::env::remove_var("AUGIT_REFRESH_TRACE_DIRECTORY"),
        }

        let files: Vec<_> = std::fs::read_dir(&trace_dir)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(files.len(), 1, "同一实例只导出一份刷新诊断");
        let value: Value =
            serde_json::from_slice(&std::fs::read(files[0].path()).unwrap()).unwrap();
        assert_eq!(value["processId"], std::process::id());
        let stages: Vec<&str> = value["samples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|sample| sample["stage"].as_str().unwrap())
            .collect();
        assert_eq!(stages, ["page-applied", "page-painted", "watch-merged"]);
        assert!(value["samples"][0].get("timestamp").is_some());
        assert!(value["samples"][0].get("utcTicks").is_some());
    }
}
