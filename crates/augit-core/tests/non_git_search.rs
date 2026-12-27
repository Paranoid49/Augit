//! 非 Git 领域规则：搜索选项、分页参数、状态文案与结果模型。

use augit_core::search::{
    FileSearchResult, FileSearchResultSet, SearchOptions, TextSearchMatch, TextSearchResult,
};
use std::path::Path;
use std::time::Duration;

#[test]
fn 搜索选项默认值与常量保持现有契约() {
    let options = SearchOptions::new("needle");
    assert_eq!(options.query, "needle");
    assert!(!options.match_case);
    assert!(!options.match_whole_word);
    assert!(!options.use_regular_expression);
    assert!(!options.include_ignored_files);
    assert_eq!(options.maximum_results, 1000);
    assert_eq!(options.skip_results, 0);
    assert!(!options.is_empty());
    assert_eq!(options.effective_maximum_results(), 1000);

    let empty = SearchOptions::new("");
    assert!(empty.is_empty());
    assert_eq!(SearchOptions::default(), empty);
    // 与原有 IsNullOrEmpty 一致：只有空字符串算空查询，空白字符不是空查询。
    assert!(!SearchOptions::new("   ").is_empty());

    let mut zero_page = SearchOptions::new("x");
    zero_page.maximum_results = 0;
    assert_eq!(zero_page.effective_maximum_results(), 1);
    zero_page.maximum_results = 37;
    zero_page.skip_results = 40;
    assert_eq!(zero_page.effective_maximum_results(), 37);

    assert_eq!(SearchOptions::MAXIMUM_FILE_RESULTS, 30);
    assert_eq!(SearchOptions::MAXIMUM_TEXT_RESULTS, 1000);
    assert_eq!(SearchOptions::TIMEOUT, Duration::from_secs(15));
    assert_eq!(
        SearchOptions::RESULTS_TRUNCATED_MESSAGE,
        "结果超过 1000 条，可以继续搜索，或缩小范围与关键词。"
    );
    assert_eq!(
        SearchOptions::SEARCH_TIMED_OUT_MESSAGE,
        "搜索超时，已保留完成的结果。"
    );
    assert_eq!(SearchOptions::SEARCH_CANCELLED_MESSAGE, "搜索已取消。");
}

#[test]
fn 文件名搜索超时文案说明已保留完成的结果() {
    let result =
        FileSearchResultSet::new(vec![FileSearchResult::new("a.cs", 0)], true, false, None);
    assert_eq!(result.notice(), Some("搜索超时，已保留完成的结果。"));
    assert_eq!(result.matches.len(), 1);
    assert_eq!(result.matches[0].relative_path, "a.cs");
    assert_eq!(result.matches[0].score, 0);
}

#[test]
fn 宿主超时说明与界面英文映射及视觉基线逐字一致() {
    let repository_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/augit-core 应位于仓库的 crates 目录下");
    let mockup = std::fs::read_to_string(repository_root.join("web/src/mockup.js"))
        .expect("读取既有视觉基线 mockup.js");
    let translations = std::fs::read_to_string(repository_root.join("web/src/ui-text.js"))
        .expect("读取既有界面文案映射 ui-text.js");
    let expected = "Search timed out; completed results are preserved.";
    assert!(translations.contains(&format!(
        "\"{}\": \"{expected}\"",
        SearchOptions::SEARCH_TIMED_OUT_MESSAGE
    )));
    assert!(mockup.contains(expected));
    assert!(translations.contains(&format!(
        "\"{}\": \"Search cancelled.\"",
        SearchOptions::SEARCH_CANCELLED_MESSAGE
    )));
}

#[test]
fn 文件名搜索取消文案与超时文案可以区分() {
    let cancelled = FileSearchResultSet::new(Vec::new(), false, true, None);
    let timed_out_both = FileSearchResultSet::new(Vec::new(), true, true, None);
    assert_eq!(cancelled.notice(), Some("搜索已取消。"));
    // 同时命中两个标记时以超时为准。
    assert_eq!(
        timed_out_both.notice(),
        Some(SearchOptions::SEARCH_TIMED_OUT_MESSAGE)
    );
    assert_ne!(cancelled.notice(), timed_out_both.notice());
    assert_eq!(cancelled.matches, timed_out_both.matches);
}

#[test]
fn 文件名搜索错误仅在未超时未取消时作为说明() {
    let error = FileSearchResultSet::new(
        vec![FileSearchResult::new("kept.txt", 10)],
        false,
        false,
        Some("搜索进程执行失败。".to_owned()),
    );
    assert_eq!(error.notice(), Some("搜索进程执行失败。"));
    assert_eq!(error.matches.len(), 1);

    let success =
        FileSearchResultSet::new(vec![FileSearchResult::new("a.txt", 1)], false, false, None);
    assert_eq!(success.notice(), None);

    let timeout_dominates_error =
        FileSearchResultSet::new(Vec::new(), true, false, Some("错误".to_owned()));
    assert_eq!(
        timeout_dominates_error.notice(),
        Some(SearchOptions::SEARCH_TIMED_OUT_MESSAGE)
    );

    let cancel_dominates_error =
        FileSearchResultSet::new(Vec::new(), false, true, Some("错误".to_owned()));
    assert_eq!(
        cancel_dominates_error.notice(),
        Some(SearchOptions::SEARCH_CANCELLED_MESSAGE)
    );
}

#[test]
fn 文本搜索的超时取消与截断各有自己的文案() {
    let timed_out = TextSearchResult::new(
        Vec::new(),
        false,
        true,
        false,
        Some(SearchOptions::SEARCH_TIMED_OUT_MESSAGE.to_owned()),
    );
    let cancelled = TextSearchResult::new(
        Vec::new(),
        false,
        false,
        true,
        Some(SearchOptions::SEARCH_CANCELLED_MESSAGE.to_owned()),
    );
    let truncated = TextSearchResult::new(Vec::new(), true, false, false, None);

    assert_eq!(
        timed_out.notice(),
        Some(SearchOptions::SEARCH_TIMED_OUT_MESSAGE)
    );
    assert_eq!(cancelled.notice(), Some("搜索已取消。"));
    assert_eq!(
        truncated.notice(),
        Some(SearchOptions::RESULTS_TRUNCATED_MESSAGE)
    );
}

#[test]
fn 文本搜索截断说明优先且结果保留已收集匹配() {
    let result = TextSearchResult::new(
        vec![
            TextSearchMatch::new("src/a.rs", 3, 5, "let result = needle;"),
            TextSearchMatch::new("src/b.rs", 9, 1, "needle()"),
        ],
        true,
        true,
        true,
        Some("底层错误".to_owned()),
    );
    assert_eq!(result.matches.len(), 2);
    assert_eq!(result.matches[0].relative_path, "src/a.rs");
    assert_eq!(result.matches[0].line_number, 3);
    assert_eq!(result.matches[0].column_number, 5);
    assert_eq!(result.matches[0].line_text, "let result = needle;");
    assert_eq!(
        result.notice(),
        Some(SearchOptions::RESULTS_TRUNCATED_MESSAGE)
    );

    let error = TextSearchResult::new(
        Vec::new(),
        false,
        false,
        false,
        Some("搜索进程执行失败。".to_owned()),
    );
    assert_eq!(error.notice(), Some("搜索进程执行失败。"));

    let no_notice = TextSearchResult::new(
        vec![TextSearchMatch::new("a", 1, 1, "x")],
        false,
        false,
        false,
        None,
    );
    assert_eq!(no_notice.notice(), None);
    assert!(!no_notice.is_truncated);
}

#[test]
fn 搜索选项与结果模型使用桥接驼峰字段名并可往返() {
    let options = SearchOptions {
        query: "Needle".to_owned(),
        match_case: true,
        match_whole_word: true,
        use_regular_expression: true,
        include_ignored_files: true,
        maximum_results: 50,
        skip_results: 100,
    };
    let value = serde_json::to_value(&options).unwrap();
    assert_eq!(value["query"], "Needle");
    assert_eq!(value["matchCase"], true);
    assert_eq!(value["matchWholeWord"], true);
    assert_eq!(value["useRegularExpression"], true);
    assert_eq!(value["includeIgnoredFiles"], true);
    assert_eq!(value["maximumResults"], 50);
    assert_eq!(value["skipResults"], 100);
    let round_trip: SearchOptions = serde_json::from_value(value).unwrap();
    assert_eq!(round_trip, options);

    // 旧载荷或桥接只给查询时，其余开关与分页字段取默认值。
    let minimal: SearchOptions = serde_json::from_str("{\"query\":\"abc\"}").unwrap();
    assert_eq!(minimal, SearchOptions::new("abc"));

    let files = FileSearchResultSet::new(
        vec![FileSearchResult::new("src/main.rs", 1)],
        false,
        true,
        None,
    );
    let files_value = serde_json::to_value(&files).unwrap();
    assert_eq!(files_value["matches"][0]["relativePath"], "src/main.rs");
    assert_eq!(files_value["matches"][0]["score"], 1);
    assert_eq!(files_value["isTimedOut"], false);
    assert_eq!(files_value["isCancelled"], true);
    assert_eq!(files_value["errorMessage"], serde_json::Value::Null);
    let files_round_trip: FileSearchResultSet = serde_json::from_value(files_value).unwrap();
    assert_eq!(files_round_trip, files);

    let text = TextSearchResult::new(
        vec![TextSearchMatch::new("src/main.rs", 12, 4, "needle here")],
        true,
        false,
        false,
        None,
    );
    let text_value = serde_json::to_value(&text).unwrap();
    assert_eq!(text_value["matches"][0]["relativePath"], "src/main.rs");
    assert_eq!(text_value["matches"][0]["lineNumber"], 12);
    assert_eq!(text_value["matches"][0]["columnNumber"], 4);
    assert_eq!(text_value["matches"][0]["lineText"], "needle here");
    assert_eq!(text_value["isTruncated"], true);
    assert_eq!(text_value["isTimedOut"], false);
    assert_eq!(text_value["isCancelled"], false);
    assert_eq!(text_value["errorMessage"], serde_json::Value::Null);
    let text_round_trip: TextSearchResult = serde_json::from_value(text_value).unwrap();
    assert_eq!(text_round_trip, text);
}
