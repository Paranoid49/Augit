//! 内置终端桥接处理器：按会话标识管理 ConPTY 生命周期。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use augit_infrastructure::terminal::{
    ConPtyTerminalSession, TerminalShellIds as InfraShellIds, TerminalShellResolver,
    TerminalShellSettings,
};

use crate::bridge::{param_i64, param_string, BridgeError, BridgeHandler};
use crate::context::{CancelToken, ServiceContext};

const DEFAULT_SESSION_ID: &str = "main";
const DEFAULT_CHUNK: usize = 128 * 1024;
const MAX_CHUNK: usize = 4 * 1024 * 1024;

struct TerminalSlot {
    session: Arc<ConPtyTerminalSession>,
}

pub struct TerminalHandler {
    context: ServiceContext,
    slots: Mutex<HashMap<String, TerminalSlot>>,
}

impl TerminalHandler {
    pub fn new(context: ServiceContext) -> Self {
        Self {
            context,
            slots: Mutex::new(HashMap::new()),
        }
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, TerminalSlot>> {
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn find_session(&self, session_id: &str) -> Option<Arc<ConPtyTerminalSession>> {
        self.slots()
            .get(session_id)
            .map(|slot| Arc::clone(&slot.session))
    }

    fn start(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let session_id = read_session_id(params);
        let columns = param_i64(params, "columns").unwrap_or(80);
        let rows = param_i64(params, "rows").unwrap_or(24);
        let settings = self.context.settings_store().load();
        let mut shell_settings = TerminalShellSettings {
            shell_id: settings.terminal_shell.clone(),
            custom_command: settings.terminal_custom_command.clone(),
            git_executable_path: settings.git_executable_path.clone(),
        };
        let requested_shell =
            param_string(params, "shellId").filter(|shell| InfraShellIds::is_known(shell));
        let requested_command = param_string(params, "customCommand");
        if let Some(shell) = requested_shell.as_deref() {
            shell_settings.shell_id = shell.to_owned();
        }
        if let Some(command) = requested_command {
            if requested_shell.is_none()
                || requested_shell.as_deref() == Some(InfraShellIds::CUSTOM)
            {
                shell_settings.custom_command = Some(command);
            }
        }

        let launch = TerminalShellResolver::resolve(&shell_settings, &self.context.workspace_root);
        let Some(info) = launch.launch_info else {
            return Ok(json!({
                "available": false,
                "sessionId": session_id,
                "reason": launch.error_message.unwrap_or_else(|| "无法解析终端 Shell。".to_owned()),
            }));
        };

        // 只有新 shell 已解析成功才替换旧会话；解析失败保留已打开的终端。
        let previous = self.slots().remove(&session_id);
        if let Some(previous) = previous {
            previous.session.stop();
        }
        if cancel.is_cancelled() {
            return Ok(json!({
                "available": false,
                "sessionId": session_id,
                "reason": "操作已取消。",
            }));
        }

        let columns = columns.clamp(20, 500) as i32;
        let rows = rows.clamp(5, 200) as i32;
        let session =
            ConPtyTerminalSession::start(&info, &self.context.workspace_root, columns, rows);
        match session {
            Ok(session) => {
                self.slots().insert(
                    session_id.clone(),
                    TerminalSlot {
                        session: Arc::new(session),
                    },
                );
                Ok(json!({
                    "available": true,
                    "sessionId": session_id,
                    "shellId": info.shell_id,
                    "displayName": info.display_name,
                }))
            }
            Err(error) => Ok(json!({
                "available": false,
                "sessionId": session_id,
                "reason": error.to_string(),
            })),
        }
    }

    fn list_shells(&self) -> Result<Value, BridgeError> {
        let settings = self.context.settings_store().load();
        let shell_settings = TerminalShellSettings {
            shell_id: settings.terminal_shell,
            custom_command: settings.terminal_custom_command,
            git_executable_path: settings.git_executable_path,
        };
        let entries =
            TerminalShellResolver::list_shells(&shell_settings, &self.context.workspace_root);
        let shells = serde_json::to_value(entries)
            .map_err(|error| BridgeError::internal(error.to_string()))?;
        Ok(json!({ "shells": shells }))
    }

    fn read(&self, params: &Value) -> Result<Value, BridgeError> {
        let session_id = read_session_id(params);
        let offset = param_i64(params, "offset").unwrap_or(0).max(0) as u64;
        let maximum = param_i64(params, "maximumLength")
            .unwrap_or(DEFAULT_CHUNK as i64)
            .clamp(1024, MAX_CHUNK as i64) as usize;
        let Some(session) = self.find_session(&session_id) else {
            return Ok(unavailable_read(&session_id, offset));
        };
        let chunk = session.read_output(offset, maximum);
        Ok(json!({
            "available": true,
            "sessionId": session_id,
            "running": chunk.running,
            "exited": chunk.exited,
            "exitCode": chunk.exit_code.unwrap_or(-1),
            "offset": chunk.offset,
            "pending": chunk.pending,
            "notifyError": chunk.notify_error,
            "outputEnded": chunk.output_ended,
            "data": chunk.data,
        }))
    }

    fn status(&self, params: &Value) -> Result<Value, BridgeError> {
        let session_id = read_session_id(params);
        let Some(session) = self.find_session(&session_id) else {
            return Ok(json!({
                "available": false,
                "sessionId": session_id,
                "running": false,
                "foreground": false,
                "exited": true,
                "exitCode": -1,
            }));
        };
        let status = session.status();
        Ok(json!({
            "available": true,
            "sessionId": session_id,
            "running": status.running,
            "foreground": status.running && status.foreground,
            "exited": status.exited,
            "exitCode": status.exit_code.unwrap_or(-1),
        }))
    }

    fn write(&self, params: &Value, cancel: &CancelToken) -> Result<Value, BridgeError> {
        let session_id = read_session_id(params);
        let data = param_string(params, "data").unwrap_or_default();
        let Some(session) = self.find_session(&session_id) else {
            return Ok(json!({ "available": false, "sessionId": session_id }));
        };
        if !session.is_running() {
            return Ok(json!({ "available": false, "sessionId": session_id }));
        }
        match session.write_cancellable(&data, || cancel.is_cancelled()) {
            Ok(()) => Ok(json!({ "available": true, "sessionId": session_id })),
            Err(_) => Ok(json!({ "available": false, "sessionId": session_id })),
        }
    }

    fn resize(&self, params: &Value) -> Result<Value, BridgeError> {
        let session_id = read_session_id(params);
        let columns = param_i64(params, "columns").unwrap_or(80).clamp(20, 500) as i32;
        let rows = param_i64(params, "rows").unwrap_or(24).clamp(5, 200) as i32;
        let Some(session) = self.find_session(&session_id) else {
            return Ok(json!({ "available": false, "sessionId": session_id }));
        };
        if session.is_running() {
            let _ = session.resize(columns, rows);
        }
        Ok(json!({ "available": true, "sessionId": session_id }))
    }

    fn stop(&self, params: &Value) -> Result<Value, BridgeError> {
        let session_id = read_session_id(params);
        let slot = self.slots().remove(&session_id);
        match slot {
            Some(slot) => {
                slot.session.stop();
                Ok(json!({ "available": true, "sessionId": session_id }))
            }
            None => Ok(json!({ "available": false, "sessionId": session_id })),
        }
    }
}

impl Drop for TerminalHandler {
    fn drop(&mut self) {
        let slots = std::mem::take(
            &mut *self
                .slots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        for slot in slots.into_values() {
            slot.session.stop();
        }
    }
}

impl BridgeHandler for TerminalHandler {
    fn handle(
        &self,
        method: &str,
        params: &Value,
        cancel: &CancelToken,
    ) -> Option<Result<Value, BridgeError>> {
        let result = match method {
            "terminal/start" => self.start(params, cancel),
            "terminal/shells" => self.list_shells(),
            "terminal/read" => self.read(params),
            "terminal/status" => self.status(params),
            "terminal/write" => self.write(params, cancel),
            "terminal/resize" => self.resize(params),
            "terminal/stop" => self.stop(params),
            _ => return None,
        };
        Some(result)
    }
}

/// 与 C# `ReadTerminalSessionId` 一致：只允许 ASCII 字母数字、连字符和下划线，最长 64。
pub fn read_session_id(params: &Value) -> String {
    let Some(value) = param_string(params, "sessionId") else {
        return DEFAULT_SESSION_ID.to_owned();
    };
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return DEFAULT_SESSION_ID.to_owned();
    }
    trimmed.to_owned()
}

fn unavailable_read(session_id: &str, offset: u64) -> Value {
    json!({
        "available": false,
        "sessionId": session_id,
        "running": false,
        "exited": true,
        "exitCode": -1,
        "offset": offset,
        "pending": 0,
        "notifyError": Value::Null,
        "outputEnded": true,
        "data": "",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn handler(dir: &std::path::Path) -> TerminalHandler {
        TerminalHandler::new(ServiceContext {
            workspace_root: dir.to_path_buf(),
            settings_file: Some(dir.join("settings.json")),
            events: Arc::new(|_, _| {}),
            updates_enabled: false,
            refresh_trace_enabled: false,
            web_root: dir.to_path_buf(),
        })
    }

    #[test]
    fn session_identifier_is_sanitized() {
        assert_eq!(read_session_id(&json!({})), "main");
        assert_eq!(read_session_id(&json!({"sessionId": " tab_2 "})), "tab_2");
        assert_eq!(read_session_id(&json!({"sessionId": "bad/id"})), "main");
        assert_eq!(
            read_session_id(&json!({"sessionId": "x".repeat(65)})),
            "main"
        );
    }

    #[test]
    fn missing_session_reports_stable_unavailable_shapes() {
        let dir = tempdir().unwrap();
        let handler = handler(dir.path());
        let read = handler
            .handle(
                "terminal/read",
                &json!({"sessionId": "tab", "offset": 42}),
                &CancelToken::new(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(read["available"], false);
        assert_eq!(read["offset"], 42);
        assert_eq!(read["outputEnded"], true);
        let status = handler
            .handle(
                "terminal/status",
                &json!({"sessionId": "tab"}),
                &CancelToken::new(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(status["exited"], true);
        assert_eq!(status["exitCode"], -1);
    }
}
