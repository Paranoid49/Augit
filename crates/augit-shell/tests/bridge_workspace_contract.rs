//! 工作区、只读文档、搜索与系统互操作桥接契约测试。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use augit_shell::bridge::{BridgeError, BridgeHandler};
use augit_shell::context::{CancelToken, ServiceContext};
use augit_shell::handlers::workspace::WorkspaceHandler;
use base64::Engine as _;
use serde_json::{json, Value};
use tempfile::TempDir;

type Events = Arc<Mutex<Vec<(String, Value)>>>;

fn test_context(root: &Path) -> (ServiceContext, Events) {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&events);
    let context = ServiceContext {
        workspace_root: root.to_path_buf(),
        settings_file: None,
        events: Arc::new(move |name, payload| {
            captured
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .push((name.to_owned(), payload));
        }),
        updates_enabled: false,
        refresh_trace_enabled: false,
        web_root: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web"),
    };
    (context, events)
}

fn workspace_handler(root: &Path) -> WorkspaceHandler {
    WorkspaceHandler::new(test_context(root).0)
}

fn repo_ripgrep() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/ripgrep/win-x64/ripgrep-15.2.0-x86_64-pc-windows-msvc/rg.exe")
}

fn call(handler: &WorkspaceHandler, method: &str, params: Value) -> Result<Value, BridgeError> {
    handler
        .handle(method, &params, &CancelToken::new())
        .unwrap_or_else(|| panic!("{method} 未由 WorkspaceHandler 处理"))
}

fn ok(handler: &WorkspaceHandler, method: &str, params: Value) -> Value {
    call(handler, method, params).unwrap_or_else(|error| panic!("{method} 失败：{error}"))
}

fn error(handler: &WorkspaceHandler, method: &str, params: Value) -> String {
    match call(handler, method, params) {
        Ok(value) => panic!("{method} 应失败却返回：{value}"),
        Err(error) => error.message,
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).expect("绝对路径")
}

fn normalized_text(path: &Path) -> String {
    absolute(path).to_string_lossy().into_owned()
}

#[test]
fn bridge_workspace_info_reports_root_name_and_validity() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path().join("My Project");
    fs::create_dir_all(&root).expect("创建工作区");
    let handler = workspace_handler(&root);

    let info = ok(&handler, "workspace/info", json!({}));
    assert_eq!(info["root"], normalized_text(&root));
    assert_eq!(info["name"], "My Project");
    assert_eq!(info["valid"], true);
    assert!(!info.get("error").is_some_and(Value::is_string));
    assert_eq!(info["refreshTrace"], false);
}

#[test]
fn bridge_workspace_info_reports_missing_root_as_invalid() {
    let temporary = TempDir::new().expect("临时目录");
    let missing = temporary.path().join("gone");
    let handler = workspace_handler(&missing);

    let info = ok(&handler, "workspace/info", json!({}));
    assert_eq!(info["valid"], false);
    assert_eq!(info["error"], "目录不存在或无法访问。");
    assert_eq!(info["root"], normalized_text(&missing));
}

#[test]
fn bridge_workspace_list_sorts_directories_first_naturally_and_hides_git() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::create_dir_all(root.join("zeta")).unwrap();
    fs::create_dir_all(root.join("alpha")).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".git/config"), "ignored").unwrap();
    fs::write(root.join("alpha/deep.txt"), "deep").unwrap();
    fs::write(root.join("b10.txt"), "10").unwrap();
    fs::write(root.join("b2.txt"), "2").unwrap();
    fs::write(root.join("a.txt"), "a").unwrap();
    let handler = workspace_handler(root);

    let listing = ok(&handler, "workspace/list", json!({"path": ""}));
    assert_eq!(listing["available"], true);
    assert_eq!(listing["path"], "");
    let names: Vec<&str> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["alpha", "zeta", "a.txt", "b2.txt", "b10.txt"]);
    for entry in listing["entries"].as_array().unwrap() {
        let name = entry["name"].as_str().unwrap();
        assert_eq!(entry["path"], name);
    }
    assert_eq!(listing["entries"][0]["isDirectory"], true);
    assert_eq!(listing["entries"][0]["canExpand"], true);
    assert_eq!(listing["entries"][0]["isReparsePoint"], false);
    assert_eq!(listing["entries"][2]["isDirectory"], false);
    assert_eq!(listing["entries"][2]["canExpand"], false);

    let child = ok(&handler, "workspace/list", json!({"path": "alpha"}));
    assert_eq!(child["path"], "alpha");
    assert_eq!(child["entries"][0]["name"], "deep.txt");
    assert_eq!(child["entries"][0]["path"], "alpha/deep.txt");
    assert!(!child.get("reason").is_some_and(Value::is_string));

    // C# `Path.Combine` 接受工作区内的绝对路径，返回的相对 path 仍由调用方原样带回。
    let absolute_child = ok(
        &handler,
        "workspace/list",
        json!({"path": normalized_text(&root.join("alpha"))}),
    );
    assert_eq!(absolute_child["available"], true);
    assert_eq!(absolute_child["entries"][0]["path"], "alpha/deep.txt");
}

#[test]
fn bridge_workspace_list_unavailable_directory_returns_reason_and_empty_entries() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());

    let listing = ok(&handler, "workspace/list", json!({"path": "missing"}));
    assert_eq!(listing["path"], "missing");
    assert_eq!(listing["available"], false);
    assert_eq!(
        listing["reason"],
        "目录不存在或无法访问，请确认工作区仍然存在。"
    );
    assert_eq!(listing["entries"], json!([]));
}

#[test]
fn bridge_workspace_list_rejects_paths_outside_workspace() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());

    let message = error(&handler, "workspace/list", json!({"path": "../outside"}));
    assert_eq!(message, "路径越出工作区：../outside");
    let message = error(&handler, "workspace/list", json!({"path": "C:\\Windows"}));
    assert!(message.starts_with("路径越出工作区："), "{message}");
    // 缺失或非字符串 path 与 C# 的 `?? string.Empty` 一致，退回根目录。
    let root = ok(&handler, "workspace/list", json!({"path": 42}));
    assert_eq!(root["available"], true);
    assert_eq!(root["path"], "");
}

#[test]
fn bridge_workspace_document_read_text_maps_status_encoding_and_line_endings() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::write(root.join("notes.txt"), "first\r\nsecond\r\n").unwrap();
    fs::write(root.join("readme.md"), "a\nb\r\n").unwrap();
    let handler = workspace_handler(root);

    let text = ok(&handler, "document/read", json!({"path": "notes.txt"}));
    assert_eq!(text["path"], "notes.txt");
    assert_eq!(text["name"], "notes.txt");
    assert_eq!(
        text["workspaceName"],
        root.file_name().unwrap().to_string_lossy().as_ref()
    );
    assert_eq!(text["fullPath"], normalized_text(&root.join("notes.txt")));
    assert_eq!(text["status"], "TextReady");
    assert_eq!(text["kind"], "Text");
    assert_eq!(text["typeName"], "UTF-8 文本");
    assert_eq!(text["fileSize"], 15);
    assert_eq!(text["text"], "first\r\nsecond\r\n");
    assert_eq!(text["message"], "");
    assert_eq!(text["encoding"], "UTF-8");
    assert_eq!(text["lineEndings"], "CRLF");
    for omitted in [
        "pixelWidth",
        "pixelHeight",
        "previewBytes",
        "dataUrl",
        "formatted",
        "jsonError",
    ] {
        assert!(text.get(omitted).is_none(), "{omitted} 不应出现：{text}");
    }

    let markdown = ok(&handler, "document/read", json!({"path": "readme.md"}));
    assert_eq!(markdown["kind"], "Markdown");
    assert_eq!(markdown["typeName"], "Markdown 文本");
    assert_eq!(markdown["encoding"], "UTF-8");
    assert_eq!(markdown["lineEndings"], "混合换行");

    let absolute = ok(
        &handler,
        "document/read",
        json!({"path": normalized_text(&root.join("notes.txt"))}),
    );
    assert_eq!(absolute["status"], "TextReady");
    assert_eq!(absolute["name"], "notes.txt");
    assert_eq!(absolute["text"], "first\r\nsecond\r\n");
}

#[test]
fn bridge_workspace_document_read_large_text_preview_keeps_preview_fields() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    let bytes = vec![b'a'; 20 * 1024 * 1024 + 16];
    fs::write(root.join("large.txt"), &bytes).unwrap();
    let handler = workspace_handler(root);

    let result = ok(&handler, "document/read", json!({"path": "large.txt"}));
    assert_eq!(result["status"], "TextPreview");
    assert_eq!(result["kind"], "Text");
    assert_eq!(result["fileSize"], bytes.len());
    assert_eq!(result["previewBytes"], 2_500 * 1024);
    assert_eq!(result["text"].as_str().unwrap().len(), 2_500 * 1024);
    assert_eq!(result["encoding"], "UTF-8");
    assert_eq!(result["lineEndings"], "无换行");
    assert_eq!(
        result["message"],
        "文件过大（20 MB）。这里显示前 2.4 MB 的只读预览。"
    );
    assert!(result.get("formatted").is_none());
    assert!(result.get("dataUrl").is_none());
}

#[test]
fn bridge_workspace_document_read_decodes_utf16_bom() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    let bytes = [0xFF, 0xFE, b'h', 0, b'i', 0, b'\r', 0, b'\n', 0];
    fs::write(root.join("utf16.txt"), bytes).unwrap();
    let handler = workspace_handler(root);

    let result = ok(&handler, "document/read", json!({"path": "utf16.txt"}));
    assert_eq!(result["status"], "TextReady");
    assert_eq!(result["kind"], "Text");
    assert_eq!(result["typeName"], "UTF-16 LE 文本");
    assert_eq!(result["fileSize"], bytes.len());
    assert_eq!(result["text"], "hi\r\n");
    assert_eq!(result["encoding"], "UTF-16 LE");
    assert_eq!(result["lineEndings"], "CRLF");
}

#[test]
fn bridge_workspace_document_read_json_formats_valid_and_reports_invalid_location() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::write(root.join("valid.json"), r#"{"b":1,"a":[true,null]}"#).unwrap();
    let invalid_source = "{\n  \"中文\":}\n";
    fs::write(root.join("invalid.json"), invalid_source).unwrap();
    let handler = workspace_handler(root);

    let valid = ok(&handler, "document/read", json!({"path": "valid.json"}));
    assert_eq!(valid["status"], "TextReady");
    assert_eq!(valid["kind"], "Json");
    assert_eq!(valid["typeName"], "JSON 文本");
    let formatted = valid["formatted"].as_str().expect("格式化文本");
    assert!(formatted.contains("\"b\": 1"), "{formatted}");
    assert!(formatted.contains("\"a\": ["), "{formatted}");
    assert!(formatted.find("\"b\"").unwrap() < formatted.find("\"a\"").unwrap());
    assert!(valid.get("jsonError").is_none());

    let invalid = ok(&handler, "document/read", json!({"path": "invalid.json"}));
    assert_eq!(invalid["status"], "TextReady");
    assert_eq!(invalid["kind"], "Json");
    assert_eq!(invalid["text"], invalid_source);
    assert_eq!(invalid["encoding"], "UTF-8");
    assert!(invalid.get("formatted").is_none());
    assert_eq!(invalid["jsonError"], json!({"line": 2, "column": 8}));
}

#[test]
fn bridge_workspace_document_read_image_returns_data_url_and_dimensions() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    // 只要求签名和 IHDR 宽高；只读服务不解码像素。
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    bytes.extend_from_slice(&2i32.to_be_bytes());
    bytes.extend_from_slice(&3i32.to_be_bytes());
    fs::write(root.join("pixel.png"), &bytes).unwrap();
    let handler = workspace_handler(root);

    let result = ok(&handler, "document/read", json!({"path": "pixel.png"}));
    assert_eq!(result["status"], "ImageReady");
    assert_eq!(result["kind"], "Png");
    assert_eq!(result["typeName"], "PNG 图片");
    assert_eq!(result["fileSize"], bytes.len());
    assert_eq!(result["pixelWidth"], 2);
    assert_eq!(result["pixelHeight"], 3);
    assert_eq!(result["message"], "");
    assert_eq!(
        result["dataUrl"],
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&bytes)
        )
    );
    for omitted in ["text", "encoding", "lineEndings", "formatted", "jsonError"] {
        assert!(
            result.get(omitted).is_none(),
            "{omitted} 不应出现：{result}"
        );
    }
}

#[test]
fn bridge_workspace_document_read_binary_invalid_and_missing_states() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::write(root.join("anim.gif"), b"GIF89a0123456789").unwrap();
    fs::write(root.join("broken.txt"), [0xC3, 0x28]).unwrap();
    let handler = workspace_handler(root);

    let binary = ok(&handler, "document/read", json!({"path": "anim.gif"}));
    assert_eq!(binary["status"], "BinarySummary");
    assert_eq!(binary["kind"], "Gif");
    assert_eq!(binary["typeName"], "GIF 二进制文件");
    assert_eq!(binary["fileSize"], 16);
    assert_eq!(
        binary["message"],
        "此文件只提供二进制摘要，可使用系统默认程序打开。"
    );
    for omitted in ["text", "encoding", "lineEndings", "dataUrl"] {
        assert!(
            binary.get(omitted).is_none(),
            "{omitted} 不应出现：{binary}"
        );
    }

    let invalid = ok(&handler, "document/read", json!({"path": "broken.txt"}));
    assert_eq!(invalid["status"], "InvalidUtf8");
    assert_eq!(invalid["kind"], "InvalidUtf8");
    assert_eq!(invalid["typeName"], "无效 UTF-8 文本");
    assert_eq!(invalid["message"], "文件不是有效的 UTF-8。");
    for omitted in ["text", "encoding", "lineEndings", "dataUrl"] {
        assert!(
            invalid.get(omitted).is_none(),
            "{omitted} 不应出现：{invalid}"
        );
    }

    let missing = ok(&handler, "document/read", json!({"path": "gone.txt"}));
    assert_eq!(missing["status"], "Missing");
    assert_eq!(missing["kind"], "Binary");
    assert_eq!(missing["typeName"], "未知文件");
    assert_eq!(missing["fileSize"], 0);
    assert_eq!(missing["message"], "文件已被删除、重命名或替换。");
    for omitted in ["text", "encoding", "lineEndings", "dataUrl"] {
        assert!(
            missing.get(omitted).is_none(),
            "{omitted} 不应出现：{missing}"
        );
    }
}

#[test]
fn bridge_workspace_document_read_requires_path_inside_workspace() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());

    assert_eq!(
        error(&handler, "document/read", json!({})),
        "document/read 需要 path 参数。"
    );
    assert_eq!(
        error(&handler, "document/read", json!({"path": 7})),
        "document/read 需要 path 参数。"
    );
    assert_eq!(
        error(&handler, "document/read", json!({"path": "../outside.txt"})),
        "路径越出工作区：../outside.txt"
    );
}

#[test]
fn bridge_workspace_json_format_valid_preserves_order_and_indentation() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());

    let result = ok(
        &handler,
        "json/format",
        json!({"text": "{\"b\":1,\"a\":[true,null]}"}),
    );
    assert_eq!(result["valid"], true);
    let formatted = result["formatted"].as_str().expect("格式化正文");
    assert!(formatted.contains("\"b\": 1"), "{formatted}");
    assert!(formatted.contains("\"a\": ["), "{formatted}");
    assert!(formatted.find("\"b\"").unwrap() < formatted.find("\"a\"").unwrap());
    assert!(formatted.contains("\n  "), "{formatted}");
    assert!(result.get("errorLine").is_none());
    assert!(result.get("errorColumn").is_none());
}

#[test]
fn bridge_workspace_json_format_invalid_reports_unicode_columns() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());

    let result = ok(&handler, "json/format", json!({"text": "{\"中文\":}"}));
    assert_eq!(result["valid"], false);
    assert!(result.get("formatted").is_none());
    assert_eq!(result["errorLine"], 1);
    assert_eq!(result["errorColumn"], 7);

    let empty = ok(&handler, "json/format", json!({"text": ""}));
    assert_eq!(empty["valid"], false);
    assert_eq!(empty["errorLine"], 1);
    assert_eq!(empty["errorColumn"], 1);
}

#[test]
fn bridge_workspace_json_format_enforces_missing_and_five_megabyte_limits() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());

    for params in [json!({}), json!({"text": null}), json!({"text": 5})] {
        assert_eq!(
            error(&handler, "json/format", params),
            "JSON 输入不能为空。"
        );
    }
    let oversized = " ".repeat(5 * 1024 * 1024 + 1);
    assert_eq!(
        error(&handler, "json/format", json!({"text": oversized})),
        "JSON 输入不能超过 5 MB。"
    );
}

#[test]
fn bridge_workspace_search_files_maps_name_directory_and_filters_by_file_name() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("main.txt"), "plain\n").unwrap();
    fs::write(root.join("other.txt"), "main appears in content only\n").unwrap();
    let (context, _) = test_context(root);
    let handler = WorkspaceHandler::with_ripgrep_path(context, repo_ripgrep());

    let result = ok(
        &handler,
        "search/files",
        json!({"query": "main", "requestId": 201}),
    );
    assert_eq!(result["available"], true);
    assert_eq!(result["timedOut"], false);
    assert_eq!(result["cancelled"], false);
    assert!(result.get("notice").is_none());
    let matches = result["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 2, "{result}");
    assert_eq!(
        matches[0],
        json!({"path": "main.txt", "name": "main.txt", "directory": ""})
    );
    assert_eq!(
        matches[1],
        json!({"path": "src\\main.rs", "name": "main.rs", "directory": "src"})
    );
}

#[test]
fn bridge_workspace_search_text_applies_options_paging_and_match_contract() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join("src/a.txt"), "Hello world\nsecond hello\n").unwrap();
    fs::write(
        root.join("many.txt"),
        (0..5).map(|i| format!("needle {i}\n")).collect::<String>(),
    )
    .unwrap();
    fs::write(root.join("ignored.txt"), "secret value\n").unwrap();
    fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
    let (context, _) = test_context(root);
    let handler = WorkspaceHandler::with_ripgrep_path(context, repo_ripgrep());

    let insensitive = ok(
        &handler,
        "search/text",
        json!({"query": "hello", "requestId": 301}),
    );
    assert_eq!(insensitive["available"], true);
    assert_eq!(insensitive["truncated"], false);
    assert_eq!(insensitive["timedOut"], false);
    assert_eq!(insensitive["cancelled"], false);
    assert!(insensitive.get("notice").is_none());
    let matches = insensitive["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 2, "{insensitive}");
    for item in matches {
        assert_eq!(item["path"], "src\\a.txt");
        assert_eq!(item["name"], "a.txt");
        assert_eq!(item["directory"], "src");
        match item["line"].as_i64().unwrap() {
            1 => {
                assert_eq!(item["column"], 1);
                assert_eq!(item["text"], "Hello world");
            }
            2 => {
                assert_eq!(item["column"], 8);
                assert_eq!(item["text"], "second hello");
            }
            other => panic!("意外的行号：{other}"),
        }
    }

    let sensitive = ok(
        &handler,
        "search/text",
        json!({"query": "Hello", "matchCase": true, "requestId": 302}),
    );
    assert_eq!(sensitive["matches"].as_array().unwrap().len(), 1);
    assert_eq!(sensitive["matches"][0]["line"], 1);

    let whole_word = ok(
        &handler,
        "search/text",
        json!({"query": "hell", "matchWholeWord": true, "requestId": 303}),
    );
    assert_eq!(whole_word["matches"], json!([]));
    let regex = ok(
        &handler,
        "search/text",
        json!({"query": "H.llo", "useRegularExpression": true, "requestId": 304}),
    );
    assert_eq!(regex["matches"].as_array().unwrap().len(), 2);

    let ignored_default = ok(
        &handler,
        "search/text",
        json!({"query": "secret", "requestId": 305}),
    );
    assert_eq!(ignored_default["matches"], json!([]));
    let ignored_included = ok(
        &handler,
        "search/text",
        json!({"query": "secret", "includeIgnoredFiles": true, "requestId": 306}),
    );
    assert_eq!(ignored_included["matches"].as_array().unwrap().len(), 1);

    let first_page = ok(
        &handler,
        "search/text",
        json!({"query": "needle", "limit": 2, "offset": 0, "requestId": 307}),
    );
    assert_eq!(first_page["matches"].as_array().unwrap().len(), 2);
    assert_eq!(first_page["truncated"], true);
    assert_eq!(
        first_page["notice"],
        "结果超过 1000 条，可以继续搜索，或缩小范围与关键词。"
    );
    let second_page = ok(
        &handler,
        "search/text",
        json!({"query": "needle", "limit": 2, "offset": 2, "requestId": 308}),
    );
    assert_eq!(second_page["matches"].as_array().unwrap().len(), 2);
    assert_eq!(second_page["matches"][0]["line"], 3);
    assert_eq!(second_page["truncated"], true);
    let last_page = ok(
        &handler,
        "search/text",
        json!({"query": "needle", "limit": 2, "offset": 4, "requestId": 309}),
    );
    assert_eq!(last_page["matches"].as_array().unwrap().len(), 1);
    assert_eq!(last_page["truncated"], false);
    assert!(last_page.get("notice").is_none());
}

#[test]
fn bridge_workspace_search_empty_query_and_unknown_cancel_are_idempotent() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::write(root.join("a.txt"), "content\n").unwrap();
    let (context, _) = test_context(root);
    let handler = WorkspaceHandler::with_ripgrep_path(context, repo_ripgrep());

    let text = ok(
        &handler,
        "search/text",
        json!({"query": "", "requestId": 401}),
    );
    assert_eq!(
        text,
        json!({
            "available": true,
            "truncated": false,
            "timedOut": false,
            "cancelled": false,
            "matches": []
        })
    );
    let files = ok(
        &handler,
        "search/files",
        json!({"query": "", "requestId": 402}),
    );
    assert_eq!(files["available"], true);
    assert_eq!(files["matches"].as_array().unwrap().len(), 1);
    assert_eq!(files["matches"][0]["path"], "a.txt");
    for request_id in [-1, 0, 999_999] {
        let cancel = ok(&handler, "search/cancel", json!({"requestId": request_id}));
        assert_eq!(cancel, json!({"cancelled": false}));
    }
}

#[test]
fn bridge_workspace_search_cancel_ends_running_ripgrep_for_matching_request_id() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::write(root.join("slow.txt"), "needle\n").unwrap();
    let fake = root.join("slow-rg.cmd");
    fs::write(
        &fake,
        [
            "@echo off",
            "echo {\"type\":\"match\",\"data\":{\"path\":{\"text\":\"slow.txt\"},\"lines\":{\"text\":\"needle\\n\"},\"line_number\":1,\"submatches\":[{\"start\":0}]}}",
            "ping -n 30 127.0.0.1 >nul",
            "",
        ]
        .join("\r\n"),
    )
    .unwrap();
    let (context, _) = test_context(root);
    let handler = Arc::new(WorkspaceHandler::with_ripgrep_path(context, fake));
    let worker = Arc::clone(&handler);
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = worker.handle(
            "search/text",
            &json!({"query": "needle", "requestId": 501}),
            &CancelToken::new(),
        );
        let _ = sender.send(result);
    });

    // 反复发送幂等取消，直到目标请求已登记并收到取消信号。
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let result = ok(&handler, "search/cancel", json!({"requestId": 501}));
        if result["cancelled"] == true {
            break;
        }
        assert!(Instant::now() < deadline, "等待搜索请求登记超时");
        std::thread::sleep(Duration::from_millis(10));
    }

    let response = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("取消后搜索应在超时前结束");
    let result = response
        .expect("search/text 已处理")
        .expect("取消不是桥接错误");
    assert_eq!(result["available"], true);
    assert_eq!(result["timedOut"], false);
    assert_eq!(result["cancelled"], true, "{result}");
    // 与 C# `SearchTextAsync` 的 `TextSearchResult.Notice` 一致：取消标记为 true，
    // 但文本搜索不额外塞入错误说明；文件名搜索才在取消时给出“搜索已取消。”。
    assert!(result.get("notice").is_none(), "{result}");
    assert!(result["matches"].as_array().unwrap().len() <= 1);
    assert_eq!(
        ok(&handler, "search/cancel", json!({"requestId": 501})),
        json!({"cancelled": false})
    );
}

#[test]
fn bridge_workspace_search_cancel_files_reports_cancelled_notice_and_partial_matches() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::write(root.join("slow-name.txt"), "needle\n").unwrap();
    let fake = root.join("slow-files-rg.cmd");
    fs::write(
        &fake,
        [
            "@echo off",
            "echo slow-name.txt",
            "ping -n 30 127.0.0.1 >nul",
            "",
        ]
        .join("\r\n"),
    )
    .unwrap();
    let (context, _) = test_context(root);
    let handler = Arc::new(WorkspaceHandler::with_ripgrep_path(context, fake));
    let worker = Arc::clone(&handler);
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = worker.handle(
            "search/files",
            &json!({"query": "slow", "requestId": 502}),
            &CancelToken::new(),
        );
        let _ = sender.send(result);
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let result = ok(&handler, "search/cancel", json!({"requestId": 502}));
        if result["cancelled"] == true {
            break;
        }
        assert!(Instant::now() < deadline, "等待文件名搜索登记超时");
        std::thread::sleep(Duration::from_millis(10));
    }
    let result = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("取消后文件名搜索应在超时前结束")
        .expect("search/files 已处理")
        .expect("取消不是桥接错误");
    assert_eq!(result["available"], true);
    assert_eq!(result["timedOut"], false);
    assert_eq!(result["cancelled"], true, "{result}");
    assert_eq!(result["notice"], "搜索已取消。");
    let matches = result["matches"].as_array().unwrap();
    assert!(matches.len() <= 1);
    if let Some(first) = matches.first() {
        assert_eq!(first["path"], "slow-name.txt");
        assert_eq!(first["name"], "slow-name.txt");
        assert_eq!(first["directory"], "");
    }
}

#[test]
fn bridge_workspace_external_launch_validates_parameters_and_workspace_containment() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    fs::write(root.join("file.txt"), "content").unwrap();
    let handler = workspace_handler(root);

    assert_eq!(
        error(&handler, "external/launch", json!({"path": "file.txt"})),
        "external/launch 需要 action 参数。"
    );
    assert_eq!(
        error(&handler, "external/launch", json!({"action": "open"})),
        "external/launch 需要 path 参数。"
    );
    assert_eq!(
        ok(
            &handler,
            "external/launch",
            json!({"action": "open", "path": "missing.txt"})
        ),
        json!({"launched": false, "reason": "只能打开当前工作区内已存在的路径。"})
    );
    assert_eq!(
        ok(
            &handler,
            "external/launch",
            json!({"action": "open", "path": "../outside.txt"})
        ),
        json!({"launched": false, "reason": "只能打开当前工作区内已存在的路径。"})
    );
    assert_eq!(
        ok(
            &handler,
            "external/launch",
            json!({"action": "not-a-real-action", "path": "file.txt"})
        ),
        json!({"launched": false, "reason": "不支持的外部打开方式。"})
    );
    // 工作区内的绝对路径同样交给安全解析器；动作映射在路径存在性校验之后。
    assert_eq!(
        ok(
            &handler,
            "external/launch",
            json!({"action": "not-a-real-action", "path": normalized_text(&root.join("file.txt"))})
        ),
        json!({"launched": false, "reason": "不支持的外部打开方式。"})
    );
}

#[test]
fn bridge_workspace_clipboard_write_empty_text_reports_reason_without_touching_clipboard() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());

    for params in [json!({}), json!({"text": ""}), json!({"text": 12})] {
        let result = ok(&handler, "clipboard/write", params);
        assert_eq!(result["copied"], false, "{result}");
        assert_eq!(result["reason"], "没有可复制的文本。", "{result}");
    }
}

#[test]
fn bridge_workspace_open_validates_missing_invalid_and_current_directory() {
    let temporary = TempDir::new().expect("临时目录");
    let workspace = temporary.path().join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    let handler = workspace_handler(&workspace);

    assert_eq!(
        error(&handler, "workspace/open", json!({})),
        "workspace/open 需要 path 参数。"
    );
    let missing = ok(
        &handler,
        "workspace/open",
        json!({"path": temporary.path().join("missing")}),
    );
    assert_eq!(missing["available"], true);
    assert_eq!(missing["opened"], "invalid");
    assert_eq!(missing["reason"], "目录不存在或不是可访问的本地目录。");

    let with_separator = format!("{}\\", normalized_text(&workspace));
    let current = ok(&handler, "workspace/open", json!({"path": with_separator}));
    assert_eq!(current, json!({"available": true, "opened": "current"}));
}

#[test]
fn bridge_workspace_audit_refresh_methods_are_noops_when_trace_is_disabled() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());

    for (method, params) in [
        (
            "audit/refresh-applied",
            json!({"stage": "applied", "path": "a.txt"}),
        ),
        ("audit/refresh-applied", json!({"stage": "painted"})),
        ("audit/refresh-mark", json!({"epochMs": "12345"})),
    ] {
        assert_eq!(ok(&handler, method, params), json!({"recorded": false}));
    }
}

#[test]
fn bridge_workspace_audit_refresh_methods_validate_stage_when_trace_is_enabled() {
    let temporary = TempDir::new().expect("临时目录");
    let (mut context, _) = test_context(temporary.path());
    context.refresh_trace_enabled = true;
    let handler = WorkspaceHandler::new(context);

    let info = ok(&handler, "workspace/info", json!({}));
    assert_eq!(info["refreshTrace"], true);
    assert_eq!(
        ok(
            &handler,
            "audit/refresh-applied",
            json!({"stage": "applied", "path": "a.txt"})
        ),
        json!({"recorded": true})
    );
    assert_eq!(
        ok(
            &handler,
            "audit/refresh-applied",
            json!({"stage": "painted"})
        ),
        json!({"recorded": true})
    );
    assert_eq!(
        ok(&handler, "audit/refresh-applied", json!({"stage": "other"})),
        json!({"recorded": false})
    );
    assert_eq!(
        ok(&handler, "audit/refresh-mark", json!({"epochMs": "12345"})),
        json!({"recorded": true})
    );
}

#[test]
fn bridge_workspace_unknown_method_is_not_claimed() {
    let temporary = TempDir::new().expect("临时目录");
    let handler = workspace_handler(temporary.path());
    assert!(handler
        .handle("git/status", &json!({}), &CancelToken::new())
        .is_none());
}

#[test]
fn bridge_workspace_changes_is_lazy_and_pushes_consumable_batches() {
    let temporary = TempDir::new().expect("临时目录");
    let root = temporary.path();
    let (context, events) = test_context(root);
    let handler = WorkspaceHandler::new(context);

    // 首次读取才建立监听；未发生事件时返回空批次。
    let primed = ok(&handler, "workspace/changes", json!({}));
    assert_eq!(
        primed,
        json!({"available": true, "files": [], "gitMetadata": false})
    );
    assert!(events.lock().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(150));

    let changed = root.join("watcher-change.txt");
    fs::write(&changed, "changed").unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if events.lock().unwrap().iter().any(|(name, payload)| {
            name == "workspace-changed"
                && payload["files"].as_array().is_some_and(|files| {
                    files.iter().any(|path| {
                        Path::new(path.as_str().unwrap_or_default())
                            .file_name()
                            .is_some_and(|name| name == "watcher-change.txt")
                    })
                })
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "等待 workspace-changed 推送超时");
        std::thread::sleep(Duration::from_millis(25));
    }
    // 等合并窗口结束，确保同一保存的后续事件也落在本批次。
    std::thread::sleep(Duration::from_millis(150));

    let batch = ok(&handler, "workspace/changes", json!({}));
    assert_eq!(batch["available"], true);
    assert_eq!(batch["gitMetadata"], false);
    let files: Vec<&str> = batch["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(
        files.iter().any(|path| Path::new(path)
            .file_name()
            .is_some_and(|name| name == "watcher-change.txt")),
        "批次缺少变更文件：{files:?}"
    );
    let pushed = events
        .lock()
        .unwrap()
        .iter()
        .filter(|(name, _)| name == "workspace-changed")
        .all(|(_, payload)| payload["gitMetadata"] == false && payload["files"].is_array());
    assert!(pushed, "推送载荷必须为 files + gitMetadata:false");

    let consumed = ok(&handler, "workspace/changes", json!({}));
    assert_eq!(consumed["files"], json!([]));
    assert_eq!(consumed["gitMetadata"], false);
}
