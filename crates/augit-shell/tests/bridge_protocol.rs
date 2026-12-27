//! 网页消息桥的协议级回归测试。

use std::sync::Arc;

use serde_json::{json, Value};

use augit_shell::bridge::Bridge;
use augit_shell::context::ServiceContext;
use tempfile::tempdir;

fn bridge(dir: &tempfile::TempDir, workspace: &std::path::Path) -> Arc<Bridge> {
    Bridge::new(ServiceContext {
        workspace_root: workspace.to_path_buf(),
        settings_file: Some(dir.path().join("settings.json")),
        events: Arc::new(|_, _| {}),
        updates_enabled: false,
        refresh_trace_enabled: false,
        web_root: workspace.to_path_buf(),
    })
}

#[test]
fn malformed_request_yields_stable_json_error() {
    let dir = tempdir().unwrap();
    let bridge = bridge(&dir, dir.path());
    let response: Value = serde_json::from_str(&bridge.handle_json("{broken")).unwrap();
    assert_eq!(response["id"], Value::Null);
    assert_eq!(response["error"], "请求或响应不是合法的 JSON。");
}

#[test]
fn nested_json_string_is_unwrapped_like_webview2_payload() {
    let dir = tempdir().unwrap();
    let bridge = bridge(&dir, dir.path());
    let inner = json!({"id": 7, "method": "missing/method", "params": {}}).to_string();
    let response: Value =
        serde_json::from_str(&bridge.handle_json(&serde_json::to_string(&inner).unwrap())).unwrap();
    assert_eq!(response["id"], 7);
    assert_eq!(response["error"], "未知的宿主方法：missing/method");
}

#[test]
fn settings_read_uses_service_context() {
    let dir = tempdir().unwrap();
    let workspace = dir.path().join("project");
    std::fs::create_dir_all(&workspace).unwrap();
    let settings_file = dir.path().join("settings.json");
    std::fs::write(
        &settings_file,
        r#"{"appearanceVersion":1,"theme":"Dark","textFontSize":16,"lastWorkspace":"X"}"#,
    )
    .unwrap();
    let bridge = Bridge::new(ServiceContext {
        workspace_root: workspace.clone(),
        settings_file: Some(settings_file),
        events: Arc::new(|_, _| {}),
        updates_enabled: false,
        refresh_trace_enabled: false,
        web_root: workspace,
    });
    let response: Value = serde_json::from_str(
        &bridge.handle_json(r#"{"id":3,"method":"settings/read","params":{}}"#),
    )
    .unwrap();
    assert_eq!(response["id"], 3);
    assert_eq!(response["result"]["theme"], "Dark");
    assert_eq!(response["result"]["fontSize"], 16.0);
    assert_eq!(response["result"]["codeFontSize"], 13.0);
    assert_eq!(response["result"]["openFiles"], json!([]));
}

#[test]
fn disabled_update_check_reports_current_version() {
    let dir = tempdir().unwrap();
    let bridge = bridge(&dir, dir.path());
    let response: Value = serde_json::from_str(
        &bridge.handle_json(r#"{"id":4,"method":"update/check","params":{}}"#),
    )
    .unwrap();
    assert_eq!(response["result"]["disabled"], true);
    assert_eq!(response["result"]["available"], false);
    assert_eq!(
        response["result"]["currentVersion"],
        env!("CARGO_PKG_VERSION")
    );
}
