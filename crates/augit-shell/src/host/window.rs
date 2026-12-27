//! 原生 Win32 无 caption 可缩放窗口，以及 WebView2 控制器、消息桥和窗口命令的承载。

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Instant;

use augit_infrastructure::settings::{SettingsStore, WindowPlacementSettings};
use serde_json::{json, Value};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Controller2, ICoreWebView2Controller3, ICoreWebView2Environment,
    ICoreWebView2EnvironmentOptions, ICoreWebView2ProcessFailedEventArgs2, ICoreWebView2Settings3,
    ICoreWebView2_3, COREWEBVIEW2_COLOR, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_REASON,
    COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DocumentTitleChangedEventHandler, NavigationCompletedEventHandler, ProcessFailedEventHandler,
    WebMessageReceivedEventHandler,
};
use windows::core::{Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HDC, HMONITOR,
    MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, ReleaseCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, IsIconic,
    IsWindow, IsZoomed, LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    SystemParametersInfoW, TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA,
    IDC_ARROW, MB_ICONERROR, MB_OK, MINMAXINFO, NCCALCSIZE_PARAMS, SM_CXDOUBLECLK,
    SM_CXVIRTUALSCREEN, SM_CYDOUBLECLK, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SPI_GETWORKAREA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ENTERSIZEMOVE,
    WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_NCCALCSIZE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST,
    WM_NCLBUTTONDOWN, WM_SETTINGCHANGE, WM_SIZE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};

use crate::bridge::Bridge;
use crate::context::{EventSink, ServiceContext};
use crate::host::{failure, frame, query, sizing, title};
use crate::options::ShellOptions;
use crate::theme::{
    detect_system_dark, is_immersive_color_set, next_on_system_change, query_value, surface_color,
};
use crate::trace::StartupStageTrace;

const WINDOW_CLASS_NAME: &str = "Augit.Shell.Window";
const WM_CAPTION_DRAG: u32 = WM_APP + 5;
const WM_CAPTION_RESIZE: u32 = WM_APP + 6;
const WM_INITIALIZE_WEBVIEW: u32 = WM_APP + 1;
const WM_POST_REPLIES: u32 = WM_APP + 3;
const FRAMELESS_OVERLAPPED_WINDOW: u32 = WS_OVERLAPPEDWINDOW.0 & !0x00C0_0000;

/// 后台线程向 UI 线程投递的 JSON 消息队列（响应与事件共用）。
#[derive(Default)]
struct ReplyQueue {
    items: Mutex<std::collections::VecDeque<String>>,
}

impl ReplyQueue {
    fn push(&self, value: String) {
        let mut items = self
            .items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        items.push_back(value);
    }

    fn pop(&self) -> Option<String> {
        let mut items = self
            .items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        items.pop_front()
    }
}

struct WindowState {
    hwnd: Cell<isize>,
    options: ShellOptions,
    persist_placement: bool,
    effective_dpi: Cell<i32>,
    in_size_move: Cell<bool>,
    size_move_dpi: Cell<i32>,
    size_move_client: Cell<sizing::PhysicalSize>,
    pending_dpi_size: Cell<Option<sizing::PhysicalSize>>,
    startup_maximized: bool,
    reported_maximized: Cell<Option<bool>>,
    notified_theme: RefCell<Option<String>>,
    last_drag_tick: Cell<i64>,
    last_drag_point: Cell<(i32, i32)>,
    pending_resize_code: Cell<i32>,
    work_area: Cell<frame::WindowFrameRect>,
    bridge: Arc<Bridge>,
    replies: Arc<ReplyQueue>,
    alive: Arc<AtomicBool>,
    hwnd_shared: Arc<AtomicIsize>,
    environment: RefCell<Option<ICoreWebView2Environment>>,
    controller: RefCell<Option<ICoreWebView2Controller>>,
    webview: RefCell<Option<ICoreWebView2>>,
    last_bounds: Cell<Option<(i32, i32)>>,
    content_ready: Cell<bool>,
}

impl WindowState {
    fn hwnd(&self) -> HWND {
        hwnd_from_raw(self.hwnd.get())
    }

    fn emit(&self, event: &str, payload: Value) {
        if !self.alive.load(Ordering::SeqCst) {
            return;
        }
        self.replies
            .push(json!({ "event": event, "payload": payload }).to_string());
        post_message(self.hwnd.get(), WM_POST_REPLIES);
    }
}

fn hwnd_from_raw(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

fn post_message(hwnd_raw: isize, message: u32) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(Some(hwnd_from_raw(hwnd_raw)), message, WPARAM(0), LPARAM(0));
    }
}

fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 原生外壳窗口。持有窗口状态 Box，窗口销毁消息到达后才由 Drop 释放。
pub struct Window {
    state: Box<WindowState>,
}

impl Window {
    /// 创建无 caption 可缩放窗口并投递 WebView2 初始化消息；此时尚未显示窗口。
    pub fn new(
        options: ShellOptions,
        saved_placement: sizing::SavedPlacement,
    ) -> Result<Self, String> {
        StartupStageTrace::current().record("window-create-start");
        let persist_placement = options.width.is_none()
            && options.height.is_none()
            && options.dpi.is_none()
            && !options.pixel_exact
            && !options.no_session_restore
            && options.scene.as_deref().map_or(true, str::is_empty);
        let alive = Arc::new(AtomicBool::new(true));
        let replies = Arc::new(ReplyQueue::default());
        let hwnd_shared = Arc::new(AtomicIsize::new(0));

        let event_alive = Arc::clone(&alive);
        let event_replies = Arc::clone(&replies);
        let event_hwnd = Arc::clone(&hwnd_shared);
        let events: EventSink = Arc::new(move |event, payload| {
            if !event_alive.load(Ordering::SeqCst) {
                return;
            }
            event_replies.push(json!({ "event": event, "payload": payload }).to_string());
            post_message(event_hwnd.load(Ordering::SeqCst), WM_POST_REPLIES);
        });
        let updates_enabled = !options.has_isolated_state() && options.scene.is_none();
        let bridge = Bridge::new(ServiceContext {
            workspace_root: options.workspace_root.clone(),
            settings_file: options.settings_file.clone(),
            events,
            updates_enabled,
            refresh_trace_enabled: false,
            web_root: options.web_root.clone(),
        });

        let mut work_area = frame::WindowFrameRect::default();
        let has_work_area = unsafe {
            let mut rect = RECT::default();
            if SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut rect as *mut RECT).cast::<c_void>()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
            {
                work_area = rect_to_frame(rect);
                true
            } else {
                false
            }
        };
        let work_width = if has_work_area { work_area.width() } else { 0 };
        let work_height = if has_work_area { work_area.height() } else { 0 };
        let screen = virtual_screen();
        let system_dpi = unsafe { GetDpiForSystem() as i32 };
        let mut effective_dpi =
            sizing::resolve_effective_dpi(options.dpi, options.pixel_exact, system_dpi);
        let placement: sizing::PhysicalPlacement;
        if options.width.is_none() && options.height.is_none() {
            let mut target_work = frame::WindowFrameRect::new(0, 0, work_width, work_height);
            let mut selected_monitor = false;
            if options.dpi.is_none() && !options.pixel_exact {
                if let Some((monitor_work, monitor_dpi)) =
                    try_resolve_startup_monitor(saved_placement.left, saved_placement.top, screen)
                {
                    target_work = monitor_work;
                    effective_dpi = monitor_dpi;
                    selected_monitor = true;
                }
            }
            if !selected_monitor {
                let (x, y) = sizing::resolve_startup_position(
                    saved_placement.left,
                    saved_placement.top,
                    effective_dpi,
                    screen,
                );
                if let Some((work, _)) =
                    try_get_monitor_at_point(x.saturating_add(1), y.saturating_add(1))
                {
                    target_work = work;
                }
            }
            placement = sizing::resolve_startup_placement_in_work_area(
                saved_placement,
                None,
                None,
                effective_dpi,
                target_work,
                screen,
            );
        } else {
            placement = sizing::resolve_startup_placement(
                saved_placement,
                options.width,
                options.height,
                effective_dpi,
                work_width,
                work_height,
                screen,
            );
        }

        let state = Box::new(WindowState {
            hwnd: Cell::new(0),
            options,
            persist_placement,
            effective_dpi: Cell::new(effective_dpi),
            in_size_move: Cell::new(false),
            size_move_dpi: Cell::new(0),
            size_move_client: Cell::new(sizing::PhysicalSize::default()),
            pending_dpi_size: Cell::new(None),
            startup_maximized: placement.is_maximized,
            reported_maximized: Cell::new(None),
            notified_theme: RefCell::new(None),
            last_drag_tick: Cell::new(0),
            last_drag_point: Cell::new((0, 0)),
            pending_resize_code: Cell::new(0),
            work_area: Cell::new(work_area),
            bridge,
            replies,
            alive,
            hwnd_shared,
            environment: RefCell::new(None),
            controller: RefCell::new(None),
            webview: RefCell::new(None),
            last_bounds: Cell::new(None),
            content_ready: Cell::new(false),
        });

        register_window_class()?;
        let instance = current_instance();
        let title_text = title::resolve(&state.options);
        let title_wide = wide_null(&title_text);
        let class_wide = wide_null(WINDOW_CLASS_NAME);
        let state_ptr = (&*state as *const WindowState) as *mut c_void;
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR::from_raw(class_wide.as_ptr()),
                PCWSTR::from_raw(title_wide.as_ptr()),
                WINDOW_STYLE(FRAMELESS_OVERLAPPED_WINDOW),
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                None,
                None,
                Some(instance),
                Some(state_ptr),
            )
        }
        .map_err(|error| format!("创建外壳窗口失败：{error}"))?;

        let raw = hwnd.0 as isize;
        state.hwnd.set(raw);
        state.hwnd_shared.store(raw, Ordering::SeqCst);
        StartupStageTrace::current().record("window-created");

        let frame_result = unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if let Err(error) = frame_result {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(format!("重算无边框窗口框架失败：{error}"));
        }
        if !unsafe { PostMessageW(Some(hwnd), WM_INITIALIZE_WEBVIEW, WPARAM(0), LPARAM(0)) }.is_ok()
        {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err("投递界面初始化消息失败。".to_owned());
        }
        Ok(Self { state })
    }

    /// 原生窗口句柄数值，供单实例登记使用。
    pub fn handle(&self) -> isize {
        self.state.hwnd.get()
    }

    /// 按保存的最大化状态显示窗口。
    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(
                self.state.hwnd(),
                if self.state.startup_maximized {
                    SW_SHOWMAXIMIZED
                } else {
                    SW_SHOW
                },
            );
        }
    }

    /// 运行 UI 消息循环直到窗口销毁并收到 `WM_QUIT`。
    ///
    /// WebView2 初始化通过嵌套消息泵等待异步创建完成；若用户在初始化期间关闭窗口，
    /// `WM_QUIT` 可能已被内层消息泵取走，因此每轮还检查窗口存活标志，避免外层循环失去退出信号。
    pub fn run_message_loop(&self) -> i32 {
        let mut message = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        loop {
            if !self.state.alive.load(Ordering::SeqCst) {
                return 0;
            }
            let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
            if result.0 == 0 {
                return 0;
            }
            if result.0 == -1 {
                return 1;
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let hwnd = self.state.hwnd();
        if !hwnd.0.is_null() && unsafe { IsWindow(Some(hwnd)).as_bool() } {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

fn current_instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .unwrap_or_default()
}

fn register_window_class() -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| unsafe {
            let module = current_instance();
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(window_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: module,
                hIcon: Default::default(),
                hCursor: cursor,
                hbrBackground: Default::default(),
                lpszMenuName: PCWSTR::null(),
                lpszClassName: windows::core::w!("Augit.Shell.Window"),
                hIconSm: Default::default(),
            };
            if RegisterClassExW(&class) == 0 {
                let error = windows::core::Error::from_thread();
                if error.code()
                    != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS.to_hresult()
                {
                    return Err(format!("注册外壳窗口类失败：{error}"));
                }
            }
            Ok(())
        })
        .clone()
}

fn rect_to_frame(rect: RECT) -> frame::WindowFrameRect {
    frame::WindowFrameRect::new(rect.left, rect.top, rect.right, rect.bottom)
}

fn virtual_screen() -> sizing::VirtualScreen {
    unsafe {
        sizing::VirtualScreen {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

fn monitor_work_area(monitor: HMONITOR) -> Option<frame::WindowFrameRect> {
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        Some(rect_to_frame(info.rcWork))
    } else {
        None
    }
}

fn try_get_monitor_work_area(hwnd: HWND) -> Option<frame::WindowFrameRect> {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    monitor_work_area(monitor)
}

fn try_get_monitor_at_point(x: i32, y: i32) -> Option<(frame::WindowFrameRect, i32)> {
    let monitor = unsafe {
        MonitorFromPoint(
            POINT { x, y },
            windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
        )
    };
    let work = monitor_work_area(monitor)?;
    let mut dpi_x = 0_u32;
    let mut dpi_y = 0_u32;
    let mut dpi = 0;
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
        && dpi_x > 0
    {
        dpi = dpi_x as i32;
    }
    Some((work, dpi))
}

fn try_resolve_startup_monitor(
    saved_left: Option<f64>,
    saved_top: Option<f64>,
    screen: sizing::VirtualScreen,
) -> Option<(frame::WindowFrameRect, i32)> {
    unsafe extern "system" fn enumerate(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let candidates = &mut *(data.0 as *mut Vec<sizing::MonitorCandidate>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return BOOL(1);
        }
        let mut dpi_x = 0_u32;
        let mut dpi_y = 0_u32;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err()
            || dpi_x == 0
        {
            return BOOL(1);
        }
        candidates.push(sizing::MonitorCandidate {
            monitor: rect_to_frame(info.rcMonitor),
            work: rect_to_frame(info.rcWork),
            dpi: dpi_x as i32,
        });
        BOOL(1)
    }
    let mut candidates: Vec<sizing::MonitorCandidate> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enumerate),
            LPARAM((&mut candidates as *mut Vec<sizing::MonitorCandidate>) as isize),
        );
    }
    let selected = sizing::try_select_startup_monitor(saved_left, saved_top, &candidates, screen)?;
    Some((selected.work, selected.dpi))
}

/// 在演示或自动化进程启动早期声明 Per-Monitor V2 DPI 感知；失败时保持系统默认行为。
pub fn enable_per_monitor_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lparam.0 as *const CREATESTRUCTW);
        let state = create.lpCreateParams as *const WindowState;
        if !state.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
            (*state).hwnd.set(hwnd.0 as isize);
            (*state)
                .hwnd_shared
                .store(hwnd.0 as isize, Ordering::SeqCst);
        }
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    if message == WM_NCDESTROY {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState;
    if state_ptr.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let state = &*state_ptr;
    match message {
        WM_NCCALCSIZE => {
            if wparam.0 != 0 && lparam.0 != 0 && IsZoomed(hwnd).as_bool() {
                if let Some(work) = try_get_monitor_work_area(hwnd) {
                    let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                    let monitor = rect_to_frame(params.rgrc[0]);
                    let client = frame::maximized_client_rect(monitor, work);
                    params.rgrc[0] = RECT {
                        left: client.left,
                        top: client.top,
                        right: client.right,
                        bottom: client.bottom,
                    };
                }
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return LRESULT(frame::HT_CLIENT as isize);
            }
            LRESULT(frame::hit_test(
                x,
                y,
                rect_to_frame(rect),
                state.effective_dpi.get(),
                IsZoomed(hwnd).as_bool(),
            ) as isize)
        }
        WM_GETMINMAXINFO => {
            if lparam.0 != 0 {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let work = state.work_area.get();
                let width = work.width().max(0);
                let height = work.height().max(0);
                let minimum = sizing::minimum_window(state.effective_dpi.get(), width, height);
                info.ptMinTrackSize.x = minimum.width;
                info.ptMinTrackSize.y = minimum.height;
            }
            LRESULT(0)
        }
        WM_SIZE => {
            sync_bounds(state);
            notify_window_state(state);
            LRESULT(0)
        }
        WM_ENTERSIZEMOVE => {
            state.in_size_move.set(true);
            state.size_move_dpi.set(state.effective_dpi.get());
            state.pending_dpi_size.set(None);
            let mut rect = RECT::default();
            state.size_move_client.set(
                if GetClientRect(hwnd, &mut rect).is_ok() && rect.right > 0 && rect.bottom > 0 {
                    sizing::PhysicalSize {
                        width: rect.right,
                        height: rect.bottom,
                    }
                } else {
                    sizing::PhysicalSize::default()
                },
            );
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            end_size_move(state);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            sync_bounds(state);
            on_dpi_changed(state, hwnd, wparam, lparam)
        }
        WM_SETTINGCHANGE => {
            on_system_setting_change(state, lparam);
            LRESULT(0)
        }
        WM_INITIALIZE_WEBVIEW => {
            initialize_webview(state);
            LRESULT(0)
        }
        WM_POST_REPLIES => {
            drain_replies(state);
            LRESULT(0)
        }
        WM_CAPTION_DRAG => {
            begin_pending_drag(state);
            LRESULT(0)
        }
        WM_CAPTION_RESIZE => {
            begin_pending_resize(state);
            LRESULT(0)
        }
        WM_CLOSE => {
            save_placement(state);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            state.alive.store(false, Ordering::SeqCst);
            state.hwnd_shared.store(0, Ordering::SeqCst);
            close_webview(state);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn close_webview(state: &WindowState) {
    let webview = state.webview.borrow_mut().take();
    let controller = state.controller.borrow_mut().take();
    let environment = state.environment.borrow_mut().take();
    if let Some(ref controller) = controller {
        unsafe {
            let _ = controller.Close();
        }
    }
    drop(webview);
    drop(controller);
    drop(environment);
    state.last_bounds.set(None);
}

fn sync_bounds(state: &WindowState) {
    let hwnd = state.hwnd();
    if hwnd.0.is_null() {
        return;
    }
    let Some(controller) = state.controller.borrow().clone() else {
        return;
    };
    let mut rect = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rect) }.is_err() {
        return;
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return;
    }
    if state.last_bounds.get() == Some((width, height)) {
        return;
    }
    state.last_bounds.set(Some((width, height)));
    unsafe {
        let _ = controller.SetBounds(RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        });
    }
}

fn window_state_value(state: &WindowState) -> Value {
    let hwnd = state.hwnd();
    if hwnd.0.is_null() {
        return json!({ "maximized": false, "minimized": false });
    }
    unsafe {
        json!({
            "maximized": IsZoomed(hwnd).as_bool(),
            "minimized": IsIconic(hwnd).as_bool(),
        })
    }
}

fn notify_window_state(state: &WindowState) {
    let value = window_state_value(state);
    let maximized = value["maximized"].as_bool().unwrap_or(false);
    if state.reported_maximized.get() == Some(maximized) {
        return;
    }
    state.reported_maximized.set(Some(maximized));
    state.emit("window/state", value);
}

fn monotonic_millis() -> i64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

fn cursor_position() -> POINT {
    let mut point = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    point
}

fn drag_anchor(point: POINT) -> isize {
    let packed = ((point.y as u32 & 0xFFFF) << 16) | (point.x as u32 & 0xFFFF);
    packed as isize
}

/// 处理标题栏空白处的按下；需要进入系统移动循环时返回待投递消息，由调用方在响应之后投递。
fn plan_window_drag_or_toggle_maximize(state: &WindowState) -> Option<u32> {
    let hwnd = state.hwnd();
    if hwnd.0.is_null() {
        return None;
    }
    let cursor = cursor_position();
    let now = monotonic_millis();
    let (previous_x, previous_y) = state.last_drag_point.get();
    let double_click = unsafe {
        frame::is_caption_double_click(
            state.last_drag_tick.get(),
            previous_x,
            previous_y,
            now,
            cursor.x,
            cursor.y,
            GetDoubleClickTime() as i32,
            GetSystemMetrics(SM_CXDOUBLECLK) / 2,
            GetSystemMetrics(SM_CYDOUBLECLK) / 2,
        )
    };
    if double_click {
        state.last_drag_tick.set(0);
        state.last_drag_point.set((0, 0));
        unsafe {
            let _ = ShowWindow(
                hwnd,
                if IsZoomed(hwnd).as_bool() {
                    SW_RESTORE
                } else {
                    SW_SHOWMAXIMIZED
                },
            );
        }
        notify_window_state(state);
        return None;
    }
    state.last_drag_tick.set(now);
    state.last_drag_point.set((cursor.x, cursor.y));
    Some(WM_CAPTION_DRAG)
}

fn begin_pending_drag(state: &WindowState) {
    let hwnd = state.hwnd();
    if hwnd.0.is_null() {
        return;
    }
    let anchor = drag_anchor(cursor_position());
    unsafe {
        let _ = ReleaseCapture();
        let _ = SendMessageW(
            hwnd,
            WM_NCLBUTTONDOWN,
            Some(WPARAM(frame::HT_CAPTION as usize)),
            Some(LPARAM(anchor)),
        );
    }
}

fn begin_pending_resize(state: &WindowState) {
    let code = state.pending_resize_code.replace(0);
    let hwnd = state.hwnd();
    if hwnd.0.is_null() || code == 0 {
        return;
    }
    let anchor = drag_anchor(cursor_position());
    unsafe {
        let _ = ReleaseCapture();
        let _ = SendMessageW(
            hwnd,
            WM_NCLBUTTONDOWN,
            Some(WPARAM(code as usize)),
            Some(LPARAM(anchor)),
        );
    }
}

/// 处理网页层报告的边缘按下；需要进入系统缩放循环时返回待投递消息。
fn plan_window_resize(state: &WindowState, params: &Value) -> Option<u32> {
    let hwnd = state.hwnd();
    if hwnd.0.is_null() || unsafe { IsZoomed(hwnd).as_bool() } {
        return None;
    }
    let edge = params.get("edge").and_then(Value::as_str);
    let code = frame::resize_code(edge);
    if code == 0 {
        return None;
    }
    state.pending_resize_code.set(code);
    Some(WM_CAPTION_RESIZE)
}

fn dispatch_window_command(
    state: &WindowState,
    method: &str,
    params: &Value,
) -> Result<(Value, Option<u32>), String> {
    let hwnd = state.hwnd();
    match method {
        "window/query" => Ok((window_state_value(state), None)),
        "window/content-ready" => {
            if !state.content_ready.replace(true) {
                StartupStageTrace::current().record("content-ready");
                let _ = StartupStageTrace::current().export();
            }
            Ok((window_state_value(state), None))
        }
        "window/drag" => {
            let follow_up = plan_window_drag_or_toggle_maximize(state);
            Ok((window_state_value(state), follow_up))
        }
        "window/minimize" => {
            if !hwnd.0.is_null() {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
            }
            Ok((window_state_value(state), None))
        }
        "window/resize" => {
            let follow_up = plan_window_resize(state, params);
            Ok((window_state_value(state), follow_up))
        }
        "window/maximize" => {
            if hwnd.0.is_null() {
                return Ok((json!({ "maximized": false, "minimized": false }), None));
            }
            let maximize = unsafe { !IsZoomed(hwnd).as_bool() };
            unsafe {
                let _ = ShowWindow(
                    hwnd,
                    if maximize {
                        SW_SHOWMAXIMIZED
                    } else {
                        SW_RESTORE
                    },
                );
            }
            Ok((json!({ "maximized": maximize, "minimized": false }), None))
        }
        "window/close" => {
            post_message(state.hwnd.get(), WM_CLOSE);
            Ok((window_state_value(state), None))
        }
        _ => Err(format!("未知的窗口方法：{method}")),
    }
}

fn on_dpi_changed(state: &WindowState, hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if state.options.dpi.is_some() || state.options.pixel_exact {
        return unsafe { DefWindowProcW(hwnd, WM_DPICHANGED, wparam, lparam) };
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) as i32 };
    let previous_dpi = state.effective_dpi.get();
    if dpi <= 0 || dpi == previous_dpi {
        return unsafe { DefWindowProcW(hwnd, WM_DPICHANGED, wparam, lparam) };
    }
    state.effective_dpi.set(dpi);
    if lparam.0 == 0 || unsafe { IsZoomed(hwnd).as_bool() } || unsafe { IsIconic(hwnd).as_bool() } {
        return unsafe { DefWindowProcW(hwnd, WM_DPICHANGED, wparam, lparam) };
    }
    let target = if state.in_size_move.get()
        && state.size_move_dpi.get() > 0
        && state.size_move_client.get().width > 0
        && state.size_move_client.get().height > 0
    {
        let client = state.size_move_client.get();
        sizing::scale_for_dpi_change(client.width, client.height, state.size_move_dpi.get(), dpi)
    } else {
        let mut current = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut current) }.is_err()
            || current.right <= current.left
            || current.bottom <= current.top
        {
            return unsafe { DefWindowProcW(hwnd, WM_DPICHANGED, wparam, lparam) };
        }
        sizing::scale_for_dpi_change(
            current.right - current.left,
            current.bottom - current.top,
            previous_dpi,
            dpi,
        )
    };
    if state.in_size_move.get() {
        state.pending_dpi_size.set(Some(target));
        return LRESULT(0);
    }
    let mut current = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut current) }.is_err()
        || current.right <= current.left
        || current.bottom <= current.top
    {
        return unsafe { DefWindowProcW(hwnd, WM_DPICHANGED, wparam, lparam) };
    }
    let mut desired = frame::WindowFrameRect::new(
        current.left,
        current.top,
        current.left.saturating_add(target.width),
        current.top.saturating_add(target.height),
    );
    if let Some(work) = try_get_monitor_work_area(hwnd) {
        desired = sizing::fit_rect(desired, work);
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            desired.left,
            desired.top,
            desired.width(),
            desired.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    LRESULT(0)
}

fn end_size_move(state: &WindowState) {
    state.in_size_move.set(false);
    let pending = state.pending_dpi_size.replace(None);
    let Some(target) = pending else {
        return;
    };
    let hwnd = state.hwnd();
    if hwnd.0.is_null() {
        return;
    }
    let mut current = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut current) }.is_err() {
        return;
    }
    let mut desired = frame::WindowFrameRect::new(
        current.left,
        current.top,
        current.left.saturating_add(target.width),
        current.top.saturating_add(target.height),
    );
    if let Some(work) = try_get_monitor_work_area(hwnd) {
        desired = sizing::fit_rect(desired, work);
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            desired.left,
            desired.top,
            desired.width(),
            desired.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

fn on_system_setting_change(state: &WindowState, lparam: LPARAM) {
    if lparam.0 == 0 {
        return;
    }
    let area_ptr = lparam.0 as *const u16;
    let mut length = 0_usize;
    unsafe {
        while *area_ptr.add(length) != 0 {
            length += 1;
            if length > 4096 {
                return;
            }
        }
        let area = String::from_utf16_lossy(std::slice::from_raw_parts(area_ptr, length));
        if !is_immersive_color_set(Some(&area)) {
            return;
        }
    }
    let current = state
        .notified_theme
        .borrow()
        .clone()
        .or_else(|| state.options.theme.clone())
        .unwrap_or_else(|| "Light".to_owned());
    let Some(next) =
        next_on_system_change(&state.options.theme_mode, detect_system_dark(), &current)
    else {
        return;
    };
    *state.notified_theme.borrow_mut() = Some(next.to_owned());
    apply_surface_color(state, next);
    state.emit("theme/changed", json!({ "theme": query_value(next) }));
}

fn apply_surface_color(state: &WindowState, theme: &str) {
    let Some(controller) = state.controller.borrow().clone() else {
        return;
    };
    let Ok(controller2) = controller.cast::<ICoreWebView2Controller2>() else {
        return;
    };
    let (r, g, b) = surface_color(theme);
    unsafe {
        let _ = controller2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
            A: 255,
            R: r,
            G: g,
            B: b,
        });
    }
}

fn save_placement(state: &WindowState) {
    if !state.persist_placement {
        return;
    }
    let hwnd = state.hwnd();
    if hwnd.0.is_null() {
        return;
    }
    let mut placement = windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT {
        length: std::mem::size_of::<windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT>()
            as u32,
        ..Default::default()
    };
    if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_err() {
        return;
    }
    let bounds = placement.rcNormalPosition;
    let physical_width = bounds.right - bounds.left;
    let physical_height = bounds.bottom - bounds.top;
    let work = state.work_area.get();
    let minimum = sizing::minimum_window(
        state.effective_dpi.get(),
        work.width().max(0),
        work.height().max(0),
    );
    if physical_width < minimum.width || physical_height < minimum.height {
        return;
    }
    let dpi = state.effective_dpi.get();
    let saved = WindowPlacementSettings {
        left: Some(sizing::to_logical(bounds.left, dpi)),
        top: Some(sizing::to_logical(bounds.top, dpi)),
        width: sizing::to_logical(physical_width, dpi),
        height: sizing::to_logical(physical_height, dpi),
        is_maximized: placement.showCmd == SW_SHOWMAXIMIZED.0 as u32,
    };
    let _ = SettingsStore::new(state.options.settings_file.clone()).update_window_placement(saved);
}

fn clean_stale_sessions(root: &std::path::Path, keep: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("Session-") {
            continue;
        }
        let path = entry.path();
        if path == keep {
            continue;
        }
        if path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

fn initialize_webview(state: &WindowState) {
    if !state.alive.load(Ordering::SeqCst) {
        return;
    }
    StartupStageTrace::current().record("webview-init-start");
    let capture = InitCapture {
        hwnd_raw: state.hwnd.get(),
        state_addr: state as *const WindowState as usize,
        bridge: Arc::clone(&state.bridge),
        replies: Arc::clone(&state.replies),
        alive: Arc::clone(&state.alive),
    };
    let result = initialize_webview_inner(state, &capture);
    if let Err(error) = result {
        if capture.alive.load(Ordering::SeqCst) && !state.hwnd().0.is_null() {
            show_message(
                state.hwnd(),
                &failure::interface_startup(&error),
                "Augit UI Failed to Load",
            );
        }
    }
}

struct InitCapture {
    hwnd_raw: isize,
    state_addr: usize,
    bridge: Arc<Bridge>,
    replies: Arc<ReplyQueue>,
    alive: Arc<AtomicBool>,
}

fn initialize_webview_inner(state: &WindowState, capture: &InitCapture) -> Result<(), String> {
    let hwnd = state.hwnd();
    let user_data_folder =
        ShellOptions::resolve_webview_data_folder(state.options.user_data_folder.as_deref());
    if ShellOptions::should_clean_default_webview_sessions(
        state.options.user_data_folder.as_deref(),
    ) {
        if let Some(parent) = user_data_folder.parent() {
            clean_stale_sessions(parent, &user_data_folder);
        }
    }
    let _ = std::fs::create_dir_all(&user_data_folder);
    let environment_options = CoreWebView2EnvironmentOptions::default();
    if let Some(arguments) = state
        .options
        .browser_arguments
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        unsafe {
            environment_options.set_additional_browser_arguments(arguments.to_owned());
        }
    }
    StartupStageTrace::current().record("environment-start");
    let environment = create_environment(user_data_folder, environment_options)?;
    StartupStageTrace::current().record("environment-ready");
    if !state.alive.load(Ordering::SeqCst) {
        return Ok(());
    }
    *state.environment.borrow_mut() = Some(environment.clone());

    let (tx, rx) = mpsc::channel();
    let environment_for_create = environment.clone();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            environment_for_create
                .CreateCoreWebView2Controller(hwnd, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error_code, controller| {
            error_code?;
            let _ =
                tx.send(controller.ok_or_else(|| {
                    windows::core::Error::from(windows::Win32::Foundation::E_POINTER)
                }));
            Ok(())
        }),
    )
    .map_err(|error| format!("{error}"))?;
    let controller = rx
        .recv()
        .map_err(|_| "等待 WebView2 控制器创建结果失败。".to_owned())?
        .map_err(|error| format!("{error}"))?;
    StartupStageTrace::current().record("controller-ready");
    if !state.alive.load(Ordering::SeqCst) {
        unsafe {
            let _ = controller.Close();
        }
        return Ok(());
    }
    *state.controller.borrow_mut() = Some(controller.clone());
    apply_surface_color(state, state.options.theme.as_deref().unwrap_or("Light"));
    let webview = unsafe { controller.CoreWebView2() }.map_err(|error| format!("{error}"))?;
    let settings = unsafe { webview.Settings() }.map_err(|error| format!("{error}"))?;
    unsafe {
        settings
            .SetAreDefaultContextMenusEnabled(false)
            .map_err(|error| format!("{error}"))?;
        settings
            .SetIsStatusBarEnabled(false)
            .map_err(|error| format!("{error}"))?;
        settings
            .SetAreDevToolsEnabled(true)
            .map_err(|error| format!("{error}"))?;
        settings
            .SetIsWebMessageEnabled(true)
            .map_err(|error| format!("{error}"))?;
    }
    if let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>() {
        unsafe {
            settings3
                .SetAreBrowserAcceleratorKeysEnabled(false)
                .map_err(|error| format!("{error}"))?;
        }
    }

    let script = concat!(
        "window.__augitErrors=[];",
        "addEventListener('error',e=>window.__augitErrors.push('error:'+(e.message||'')+' @'+(e.filename||'')+':'+(e.lineno||0)));",
        "addEventListener('unhandledrejection',e=>window.__augitErrors.push('reject:'+String(e.reason&&e.reason.message||e.reason)));"
    );
    let webview_for_script = webview.clone();
    AddScriptToExecuteOnDocumentCreatedCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            let js = webview2_com::CoTaskMemPWSTR::from(script);
            webview_for_script
                .AddScriptToExecuteOnDocumentCreated(*js.as_ref().as_pcwstr(), &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(|error_code, _id| error_code),
    )
    .map_err(|error| format!("{error}"))?;
    StartupStageTrace::current().record("script-ready");
    if !state.alive.load(Ordering::SeqCst) {
        return Ok(());
    }

    let host = wide_null(query::VIRTUAL_HOST);
    let folder = wide_null(&state.options.web_root.to_string_lossy());
    let webview3 = webview
        .cast::<ICoreWebView2_3>()
        .map_err(|error| format!("{error}"))?;
    unsafe {
        webview3
            .SetVirtualHostNameToFolderMapping(
                PCWSTR::from_raw(host.as_ptr()),
                PCWSTR::from_raw(folder.as_ptr()),
                COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
            )
            .map_err(|error| format!("{error}"))?;
    }

    let hwnd_raw = capture.hwnd_raw;
    let state_addr = capture.state_addr;
    let replies = Arc::clone(&capture.replies);
    let bridge = Arc::clone(&capture.bridge);
    let alive = Arc::clone(&capture.alive);
    let message_handler = WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
        if let Some(args) = args {
            let mut message = windows::core::PWSTR::null();
            if unsafe { args.WebMessageAsJson(&mut message) }.is_ok() {
                let raw = webview2_com::CoTaskMemPWSTR::from(message).to_string();
                handle_web_message(
                    &raw,
                    hwnd_raw,
                    state_addr,
                    Arc::clone(&bridge),
                    Arc::clone(&replies),
                    Arc::clone(&alive),
                );
            }
        }
        Ok(())
    }));
    let mut token = 0_i64;
    unsafe {
        webview
            .add_WebMessageReceived(&message_handler, &mut token)
            .map_err(|error| format!("{error}"))?;
    }

    let nav_web_root = state.options.web_root.to_string_lossy().into_owned();
    let nav_alive = Arc::clone(&capture.alive);
    let navigation_handler =
        NavigationCompletedEventHandler::create(Box::new(move |_sender, args| {
            if !nav_alive.load(Ordering::SeqCst) {
                return Ok(());
            }
            let Some(args) = args else {
                return Ok(());
            };
            let mut success = BOOL(0);
            let is_success = unsafe { args.IsSuccess(&mut success) }.is_ok() && success.as_bool();
            if is_success {
                StartupStageTrace::current().record("navigation-completed");
                return Ok(());
            }
            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
            let _ = unsafe { args.WebErrorStatus(&mut status) };
            if nav_alive.load(Ordering::SeqCst) && hwnd_raw != 0 {
                show_message(
                    hwnd_from_raw(hwnd_raw),
                    &failure::navigation(&format!("WebView2 error {}", status.0), &nav_web_root),
                    "Augit",
                );
            }
            Ok(())
        }));
    let mut token = 0_i64;
    unsafe {
        webview
            .add_NavigationCompleted(&navigation_handler, &mut token)
            .map_err(|error| format!("{error}"))?;
    }

    let process_alive = Arc::clone(&capture.alive);
    let process_handler = ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
        if !process_alive.load(Ordering::SeqCst) {
            return Ok(());
        }
        let Some(args) = args else {
            return Ok(());
        };
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
        let _ = unsafe { args.ProcessFailedKind(&mut kind) };
        let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON(0);
        let mut exit_code = 0_i32;
        if let Ok(args2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
            let _ = unsafe { args2.Reason(&mut reason) };
            let _ = unsafe { args2.ExitCode(&mut exit_code) };
        }
        if process_alive.load(Ordering::SeqCst) && hwnd_raw != 0 {
            show_message(
                hwnd_from_raw(hwnd_raw),
                &failure::renderer(
                    &format!("WebView2 process kind {}", kind.0),
                    &format!("reason {}, exit code {exit_code}", reason.0),
                ),
                "Augit",
            );
        }
        Ok(())
    }));
    let mut token = 0_i64;
    unsafe {
        webview
            .add_ProcessFailed(&process_handler, &mut token)
            .map_err(|error| format!("{error}"))?;
    }

    let title_hwnd_raw = capture.hwnd_raw;
    let title_handler = DocumentTitleChangedEventHandler::create(Box::new(move |sender, _args| {
        let Some(sender) = sender else {
            return Ok(());
        };
        let mut title = windows::core::PWSTR::null();
        if unsafe { sender.DocumentTitle(&mut title) }.is_ok() {
            let title = webview2_com::CoTaskMemPWSTR::from(title).to_string();
            if !title.trim().is_empty() && title_hwnd_raw != 0 {
                let wide = wide_null(&title);
                unsafe {
                    let _ = SetWindowTextW(
                        hwnd_from_raw(title_hwnd_raw),
                        PCWSTR::from_raw(wide.as_ptr()),
                    );
                }
            }
        }
        Ok(())
    }));
    let mut token = 0_i64;
    unsafe {
        webview
            .add_DocumentTitleChanged(&title_handler, &mut token)
            .map_err(|error| format!("{error}"))?;
    }

    if let Some(dpi) = state.options.dpi {
        let controller3 = controller
            .cast::<ICoreWebView2Controller3>()
            .map_err(|error| format!("{error}"))?;
        unsafe {
            controller3
                .SetShouldDetectMonitorScaleChanges(false)
                .map_err(|error| format!("{error}"))?;
            controller3
                .SetRasterizationScale(dpi as f64 / f64::from(sizing::BASELINE_DPI))
                .map_err(|error| format!("{error}"))?;
        }
    } else if state.options.pixel_exact {
        let controller3 = controller
            .cast::<ICoreWebView2Controller3>()
            .map_err(|error| format!("{error}"))?;
        unsafe {
            controller3
                .SetShouldDetectMonitorScaleChanges(false)
                .map_err(|error| format!("{error}"))?;
            controller3
                .SetRasterizationScale(1.0)
                .map_err(|error| format!("{error}"))?;
        }
    }
    unsafe {
        let _ = controller.SetIsVisible(true);
    }
    *state.webview.borrow_mut() = Some(webview.clone());
    sync_bounds(state);

    let url = query::build_entry_url(&state.options);
    let url_wide = wide_null(&url);
    StartupStageTrace::current().record("navigation-start");
    unsafe {
        webview
            .Navigate(PCWSTR::from_raw(url_wide.as_ptr()))
            .map_err(|error| format!("{error}"))?;
    }
    Ok(())
}

fn create_environment(
    user_data_folder: std::path::PathBuf,
    options: CoreWebView2EnvironmentOptions,
) -> Result<ICoreWebView2Environment, String> {
    let (tx, rx) = mpsc::channel();
    let user_data = wide_null(&user_data_folder.to_string_lossy());
    let options: ICoreWebView2EnvironmentOptions = options.into();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR::from_raw(user_data.as_ptr()),
                &options,
                &handler,
            )
            .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error_code, environment| {
            error_code?;
            let _ =
                tx.send(environment.ok_or_else(|| {
                    windows::core::Error::from(windows::Win32::Foundation::E_POINTER)
                }));
            Ok(())
        }),
    )
    .map_err(|error| format!("创建 WebView2 环境失败：{error}"))?;
    rx.recv()
        .map_err(|_| "等待 WebView2 环境创建结果失败。".to_owned())?
        .map_err(|error| format!("创建 WebView2 环境失败：{error}"))
}

fn handle_web_message(
    raw: &str,
    hwnd_raw: isize,
    state_addr: usize,
    bridge: Arc<Bridge>,
    replies: Arc<ReplyQueue>,
    alive: Arc<AtomicBool>,
) {
    if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
        let parsed = parsed
            .as_str()
            .and_then(|inner| serde_json::from_str::<Value>(inner).ok())
            .unwrap_or(parsed);
        if let Some(method) = parsed.get("method").and_then(Value::as_str) {
            if method.starts_with("window/") {
                let id = parsed.get("id").cloned().unwrap_or(Value::Null);
                let params = parsed.get("params").cloned().unwrap_or_else(|| json!({}));
                let response = if state_addr == 0 || !alive.load(Ordering::SeqCst) {
                    (json!({ "id": id, "error": "窗口不可用。" }), None)
                } else {
                    let state = unsafe { &*(state_addr as *const WindowState) };
                    match dispatch_window_command(state, method, &params) {
                        Ok((result, follow_up)) => {
                            (json!({ "id": id, "result": result }), follow_up)
                        }
                        Err(error) => (json!({ "id": id, "error": error }), None),
                    }
                };
                let (response, follow_up) = response;
                replies.push(response.to_string());
                post_message(hwnd_raw, WM_POST_REPLIES);
                if let Some(message) = follow_up {
                    post_message(hwnd_raw, message);
                }
                return;
            }
        }
    }
    let raw = raw.to_owned();
    let spawn_result = std::thread::Builder::new()
        .name("augit-bridge-dispatch".to_owned())
        .spawn(move || {
            let response = bridge.handle_json(&raw);
            if alive.load(Ordering::SeqCst) {
                replies.push(response);
                post_message(hwnd_raw, WM_POST_REPLIES);
            }
        });
    if let Err(error) = spawn_result {
        let _ = error;
    }
}

fn drain_replies(state: &WindowState) {
    let Some(webview) = state.webview.borrow().clone() else {
        return;
    };
    while let Some(response) = state.replies.pop() {
        if !state.alive.load(Ordering::SeqCst) {
            break;
        }
        let wide = wide_null(&response);
        unsafe {
            let _ = webview.PostWebMessageAsJson(PCWSTR::from_raw(wide.as_ptr()));
        }
    }
}

fn show_message(hwnd: HWND, text: &str, caption: &str) {
    let text = wide_null(text);
    let caption = wide_null(caption);
    unsafe {
        let _ = MessageBoxW(
            Some(hwnd),
            PCWSTR::from_raw(text.as_ptr()),
            PCWSTR::from_raw(caption.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// 探测 Evergreen WebView2 运行时是否可用。
pub fn webview2_runtime_version() -> Option<String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
    let mut version = windows::core::PWSTR::null();
    let result =
        unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
    if result.is_err() || version.is_null() {
        return None;
    }
    let version = webview2_com::CoTaskMemPWSTR::from(version).to_string();
    if version.is_empty() {
        None
    } else {
        Some(version)
    }
}

/// 将启动时保存的窗口摆放转换为纯逻辑坐标准备值。
pub fn saved_from_settings(window: &WindowPlacementSettings) -> sizing::SavedPlacement {
    sizing::SavedPlacement {
        left: window.left,
        top: window.top,
        width: window.width,
        height: window.height,
        is_maximized: window.is_maximized,
    }
}
