//! 宿主无法呈现网页时的固定英文说明，不直接展示异常堆栈或本地化内部错误。

const RUNTIME_DOWNLOADS: &str = "Download the official runtime if it is missing:\n  WebView2 Runtime: https://developer.microsoft.com/microsoft-edge/webview2/";

/// 启动失败（窗口尚未呈现网页时）。
pub fn startup(reason: &str) -> String {
    format!(
        "Augit could not start.\nCheck the Microsoft Edge WebView2 Runtime and the application files.\n{RUNTIME_DOWNLOADS}\nError: {reason}"
    )
}

/// 窗口已创建但界面加载失败。
pub fn interface_startup(reason: &str) -> String {
    format!(
        "The Augit interface could not be loaded.\nCheck the Microsoft Edge WebView2 Runtime and the application files.\n{RUNTIME_DOWNLOADS}\nError: {reason}"
    )
}

/// 便携包缺少 WebView2 运行时。
pub fn missing_webview2() -> String {
    "Augit needs the Microsoft Edge WebView2 Runtime to show its interface.\nInstall the Evergreen WebView2 Runtime from Microsoft:\nhttps://developer.microsoft.com/microsoft-edge/webview2/\nPortable builds never install runtimes automatically. Start Augit again after installing it.".to_owned()
}

/// 虚拟主机导航失败。
pub fn navigation(status: &str, resource_root: &str) -> String {
    format!("The interface resources could not be loaded: {status}.\nResource directory: {resource_root}")
}

/// 渲染进程失败。
pub fn renderer(kind: &str, reason: &str) -> String {
    format!("The interface rendering process stopped: {kind} ({reason}).\nClose and reopen this window.")
}
