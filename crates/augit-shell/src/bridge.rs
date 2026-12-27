//! 网页消息桥：解析 `{ id, method, params }`，按能力域分发并统一包装应答。

use std::sync::Arc;

use serde_json::{json, Value};

use crate::context::{CancelToken, ServiceContext};
use crate::handlers;

/// 校验类失败使用应用自己的中文提示；其他内部错误只回传稳定类别。
#[derive(Debug, Clone)]
pub struct BridgeError {
    pub message: String,
}

impl BridgeError {
    pub fn validation(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            message: format!("内部错误：{}", message.into()),
        }
    }
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BridgeError {}

/// 各能力域处理器共同实现的同步接口；耗时操作由处理器自身在工作线程执行。
pub trait BridgeHandler: Send + Sync {
    /// 返回 `None` 表示方法不属于本处理器，交给下一个处理器。
    fn handle(
        &self,
        method: &str,
        params: &Value,
        cancel: &CancelToken,
    ) -> Option<Result<Value, BridgeError>>;
}

/// 业务消息桥。窗口命令 `window/*` 由原生窗口先截获，不进入这里。
pub struct Bridge {
    handlers: Vec<Box<dyn BridgeHandler>>,
}

impl Bridge {
    pub fn new(context: ServiceContext) -> Arc<Self> {
        Arc::new(Self {
            handlers: vec![
                Box::new(handlers::workspace::WorkspaceHandler::new(context.clone())),
                Box::new(handlers::git::GitHandler::new(context.clone())),
                Box::new(handlers::terminal::TerminalHandler::new(context.clone())),
                Box::new(handlers::settings::SettingsHandler::new(context)),
            ],
        })
    }

    pub fn dispatch(
        &self,
        method: &str,
        params: &Value,
        cancel: &CancelToken,
    ) -> Result<Value, BridgeError> {
        for handler in &self.handlers {
            if let Some(result) = handler.handle(method, params, cancel) {
                return result;
            }
        }
        Err(BridgeError::validation(format!("未知的宿主方法：{method}")))
    }

    /// 处理一条原始网页消息并返回可直接交给 `PostWebMessageAsJson` 的 JSON。
    pub fn handle_json(&self, raw: &str) -> String {
        self.handle_json_with_cancel(raw, CancelToken::new())
    }

    pub fn handle_json_with_cancel(&self, raw: &str, cancel: CancelToken) -> String {
        let mut id = Value::Null;
        let parsed = match parse_request(raw) {
            Ok(value) => value,
            Err(message) => {
                return serialize_response(id, Err(BridgeError::validation(message)));
            }
        };
        if let Some(value) = parsed.get("id") {
            id = value.clone();
        }
        let method = parsed
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if method.is_empty() {
            return serialize_response(id, Err(BridgeError::validation("请求缺少 method。")));
        }
        let params = parsed.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = self.dispatch(&method, &params, &cancel);
        serialize_response(id, result)
    }
}

fn parse_request(raw: &str) -> Result<Value, String> {
    let root: Value =
        serde_json::from_str(raw).map_err(|_| "请求或响应不是合法的 JSON。".to_owned())?;
    if let Some(inner) = root.as_str() {
        return serde_json::from_str(inner).map_err(|_| "请求或响应不是合法的 JSON。".to_owned());
    }
    if !root.is_object() {
        return Err("请求或响应不是合法的 JSON。".to_owned());
    }
    Ok(root)
}

fn serialize_response(id: Value, result: Result<Value, BridgeError>) -> String {
    let payload = match result {
        Ok(value) => json!({ "id": id, "result": value }),
        Err(error) => json!({ "id": id, "error": error.message }),
    };
    payload.to_string()
}

/// 读取字符串参数；对象缺失或类型不符时返回 `None`。
pub fn param_str<'a>(params: &'a Value, name: &str) -> Option<&'a str> {
    params.get(name).and_then(Value::as_str)
}

pub fn param_string(params: &Value, name: &str) -> Option<String> {
    param_str(params, name).map(ToOwned::to_owned)
}

pub fn param_bool(params: &Value, name: &str) -> Option<bool> {
    params.get(name).and_then(Value::as_bool)
}

pub fn param_i64(params: &Value, name: &str) -> Option<i64> {
    params.get(name).and_then(Value::as_i64)
}

pub fn param_u64(params: &Value, name: &str) -> Option<u64> {
    params.get(name).and_then(Value::as_u64)
}

pub fn param_f64(params: &Value, name: &str) -> Option<f64> {
    params.get(name).and_then(Value::as_f64)
}

pub fn param_string_list(params: &Value, name: &str) -> Option<Vec<String>> {
    params.get(name).and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect()
    })
}
