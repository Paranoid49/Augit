//! Augit 可执行入口：解析启动参数，初始化原生窗口与 WebView2，并运行消息循环。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use augit_shell::host::{failure, registry, window};
use augit_shell::options::{arguments_from_os, local_app_data_dir, ShellOptions};
use augit_shell::startup;
use augit_shell::theme;
use augit_shell::trace::StartupStageTrace;
use augit_shell::updater;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

fn main() {
    let arguments = arguments_from_os(std::env::args_os().skip(1));
    let code = run(arguments);
    std::process::exit(code);
}

fn run(arguments: Vec<String>) -> i32 {
    StartupStageTrace::current().record("main-entry");
    // 更新器模式必须先于 WebView2、COM 与窗口初始化。
    if updater::is_update_invocation(&arguments) {
        return updater::run(&arguments);
    }

    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok();
    if let Err(error) = com {
        show_error(
            None,
            &failure::startup(&format!("COM initialization failed: {error}")),
            "Augit",
        );
        return 1;
    }
    window::enable_per_monitor_dpi_awareness();

    if window::webview2_runtime_version().is_none() {
        show_error(None, &failure::missing_webview2(), "Augit");
        return 1;
    }

    let options = match ShellOptions::parse_strings(&arguments) {
        Ok(options) => options,
        Err(error) => {
            log_error("startup", &error);
            show_error(None, &failure::startup(&error), "Augit");
            return 1;
        }
    };
    StartupStageTrace::current().record("runtime-probe-options");

    let settings_file = options.settings_file.clone();
    let mut options = options;
    let settings = startup::load_settings(settings_file.as_deref());
    let system_is_dark = theme::detect_system_dark();
    let _ = startup::resolve_theme(&mut options, &settings, system_is_dark);
    options = startup::resolve_workspace(&options, &settings);
    options = startup::resolve_launch_workspace(&options);
    if let Err(error) = startup::remember_opened_workspace(&options) {
        log_error("recent-workspace-failed", &error.to_string());
    }
    StartupStageTrace::current().record("settings-workspace");

    // 同一工作区已有窗口时激活原窗口并退出；场景与隔离实例不参与复用。
    if options.should_reuse_workspace_window() && registry::try_activate(&options.workspace_root) {
        return 0;
    }

    let saved = window::saved_from_settings(&settings.window);
    let shell = match window::Window::new(options.clone(), saved) {
        Ok(shell) => shell,
        Err(error) => {
            log_error("startup", &error);
            show_error(None, &failure::startup(&error), "Augit");
            return 1;
        }
    };
    shell.show();
    StartupStageTrace::current().record("window-shown");
    let registration = if !options.has_isolated_state() {
        registry::register(shell.handle(), &options.workspace_root)
    } else {
        None
    };
    let exit_code = shell.run_message_loop();
    // 窗口销毁路径已经关闭 WebView2 控制器并保存摆放；这里先清除单实例登记，再直接结束进程。
    // 避免等待仍在收尾的桥接工作线程或被其占用的 DLL 卸载锁，确保 WM_CLOSE 后进程立即退出。
    drop(registration);
    unsafe {
        windows::Win32::System::Threading::ExitProcess(exit_code as u32);
    }
}

fn show_error(parent: Option<windows::Win32::Foundation::HWND>, text: &str, caption: &str) {
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let caption: Vec<u16> = caption.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            parent,
            windows::core::PCWSTR::from_raw(text.as_ptr()),
            windows::core::PCWSTR::from_raw(caption.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn log_error(context: &str, message: &str) {
    let directory: PathBuf = local_app_data_dir().join("Augit").join("logs");
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    let line = format!(
        "{} [ERROR] {context}: {message}\r\n",
        chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, false)
    );
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("augit.log"))
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(line.as_bytes())
        });
}
