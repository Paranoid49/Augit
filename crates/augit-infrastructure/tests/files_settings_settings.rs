//! 设置归一化、旧外观迁移、会话隔离与原子持久化测试。

use std::fs;
use std::path::Path;

use augit_infrastructure::settings::{
    SessionUpdate, SettingsStore, TerminalShellIds, ToolWindowLayoutSettings,
    WindowPlacementSettings,
};
use tempfile::tempdir;

fn store_in(dir: &Path) -> SettingsStore {
    SettingsStore::new(Some(dir.join("settings.json")))
}

#[test]
fn default_settings_serde_contract_is_camel_case() {
    let settings = augit_infrastructure::settings::ApplicationSettings::default();
    assert_eq!(settings.theme, "System");
    assert_eq!(settings.ui_font_size(), 12.0);
    assert_eq!(settings.font_size, 13.0);
    assert_eq!(settings.text_font_family, "Microsoft YaHei UI");
    assert_eq!(settings.monospace_font_family, "JetBrains Mono");
    assert_eq!(
        settings.terminal_shell,
        TerminalShellIds::WINDOWS_POWERSHELL
    );
    assert!(settings.show_git_branches_tags);
    assert!(settings.group_branches_by_directory);
    assert_eq!(settings.window.width, 1180.0);
    assert_eq!(settings.window.height, 760.0);

    let json = serde_json::to_string(&settings).unwrap();
    for key in [
        "\"appearanceVersion\"",
        "\"textFontFamily\"",
        "\"monospaceFontFamily\"",
        "\"textFontSize\"",
        "\"gitExecutablePath\"",
        "\"terminalShell\"",
        "\"showGitBranchesTags\"",
        "\"groupBranchesByDirectory\"",
        "\"hideLargeFileWarning\"",
        "\"toolWindows\"",
        "\"openFiles\"",
        "\"activeFile\"",
        "\"expandedDirectories\"",
        "\"recentWorkspaces\"",
    ] {
        assert!(json.contains(key), "missing {key}: {json}");
    }
    assert!(!json.contains("appearance_version"));
    let roundtrip = serde_json::from_str(&json).unwrap();
    assert_eq!(settings, roundtrip);
    assert_eq!(
        TerminalShellIds::normalize(Some("Unknown")),
        "WindowsPowerShell"
    );
    assert_eq!(TerminalShellIds::normalize(Some("Custom")), "Custom");
}

#[test]
fn missing_corrupt_and_wrong_shape_settings_fall_back_to_default() {
    let dir = tempdir().unwrap();
    let store = store_in(dir.path());
    let missing = store.load();
    assert_eq!(missing.theme, "System");
    assert_eq!(missing.ui_font_size(), 12.0);
    assert_eq!(missing.font_size, 13.0);

    for corrupt in [
        "{损坏",
        "",
        "null",
        "[]",
        "{\"theme\":42}",
        "{\"openFiles\":\"not-an-array\"}",
        "{\"window\":{\"width\":\"wide\"}}",
    ] {
        fs::write(store.settings_path(), corrupt).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.theme, "System", "payload {corrupt}");
        assert_eq!(loaded.ui_font_size(), 12.0, "payload {corrupt}");
        assert_eq!(loaded.font_size, 13.0, "payload {corrupt}");
        assert_eq!(loaded.terminal_shell, "WindowsPowerShell");
        assert_eq!(loaded.appearance_version, 1);
    }
}

#[test]
fn load_rejects_unknown_enums_and_clamps_out_of_range_values() {
    let dir = tempdir().unwrap();
    let store = store_in(dir.path());
    fs::write(
        store.settings_path(),
        r#"{
            "appearanceVersion": 1,
            "theme": "Purple",
            "terminalShell": "Fish",
            "textFontSize": 100,
            "fontSize": 25,
            "window": { "left": 1e999, "width": -10, "height": 99999 },
            "toolWindows": { "projectPanelWidth": 99999, "bottomPanelHeight": -5 }
        }"#,
    )
    .unwrap();
    // 1e999 不是可表示的有限 JSON 数字，读取整体安全回退默认。
    let invalid_json_number = store.load();
    assert_eq!(invalid_json_number.theme, "System");
    assert_eq!(invalid_json_number.ui_font_size(), 12.0);

    fs::write(
        store.settings_path(),
        r#"{
            "appearanceVersion": 1,
            "theme": "Purple",
            "terminalShell": "Fish",
            "textFontSize": 100,
            "fontSize": 25,
            "window": { "width": -10, "height": 99999 },
            "toolWindows": { "projectPanelWidth": 99999, "bottomPanelHeight": -5 }
        }"#,
    )
    .unwrap();
    let actual = store.load();
    assert_eq!(actual.theme, "System");
    assert_eq!(actual.terminal_shell, "WindowsPowerShell");
    assert_eq!(actual.ui_font_size(), 40.0);
    assert_eq!(actual.font_size, 13.0);
    assert_eq!(actual.window.width, 320.0);
    assert_eq!(actual.window.height, 20_000.0);
    assert_eq!(actual.tool_windows.project_panel_width, Some(1600.0));
    assert_eq!(actual.tool_windows.bottom_panel_height, Some(180.0));
}

#[test]
fn old_appearance_migrates_once_and_preserves_workspace_session() {
    let dir = tempdir().unwrap();
    let store = store_in(dir.path());
    let original = r#"{"theme":"Dark","textFontFamily":"Segoe UI","textFontSize":14,"monospaceFontFamily":"Consolas","fontSize":17,"lastWorkspace":"D:\\repo","openFiles":["a.cs"],"activeFile":"a.cs","toolWindows":{"projectPanelWidth":327},"gitExecutablePath":"custom-git.exe"}"#;
    fs::write(store.settings_path(), original).unwrap();

    let actual = store.load();
    assert_eq!(actual.theme, "Light");
    assert_eq!(actual.text_font_family, "Microsoft YaHei UI");
    assert_eq!(actual.ui_font_size(), 12.0);
    assert_eq!(actual.monospace_font_family, "JetBrains Mono");
    assert_eq!(actual.font_size, 13.0);
    assert_eq!(actual.appearance_version, 1);
    assert_eq!(actual.last_workspace.as_deref(), Some(r"D:\repo"));
    assert_eq!(actual.open_files, vec!["a.cs"]);
    assert_eq!(actual.active_file.as_deref(), Some("a.cs"));
    assert_eq!(actual.tool_windows.project_panel_width, Some(327.0));
    assert_eq!(
        actual.git_executable_path.as_deref(),
        Some("custom-git.exe")
    );
    // 读取迁移不修改磁盘原文件。
    assert_eq!(fs::read_to_string(store.settings_path()).unwrap(), original);

    // 迁移后只保留用户界面偏好，正文等宽字体与字号固定。
    let migrated = actual.clone();
    let mut updated = migrated.clone();
    updated.theme = "Dark".to_owned();
    updated.text_font_size = Some(15.0);
    updated.font_size = 22.0;
    updated.monospace_font_family = "Consolas".to_owned();
    store.save(&updated).unwrap();
    let saved = store.load();
    assert_eq!(saved.theme, "Dark");
    assert_eq!(saved.ui_font_size(), 15.0);
    assert_eq!(saved.font_size, 13.0);
    assert_eq!(saved.monospace_font_family, "JetBrains Mono");
    assert_eq!(saved.text_font_family, "Microsoft YaHei UI");
    assert_eq!(saved.appearance_version, 1);
}

#[test]
fn legacy_pascal_case_and_newer_appearance_version_are_supported() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, r#"{"Theme":"Dark","LastWorkspace":"C:\\workspace"}"#).unwrap();
    let store = SettingsStore::new(Some(path.clone()));
    let migrated = store.load();
    assert_eq!(migrated.theme, "Light");
    assert_eq!(migrated.appearance_version, 1);
    assert_eq!(migrated.last_workspace.as_deref(), Some(r"C:\workspace"));

    fs::write(
        &path,
        r#"{"appearanceVersion":1,"theme":"Dark","textFontSize":15,"fontSize":22,"textFontFamily":"Consolas","monospaceFontFamily":"Consolas"}"#,
    )
    .unwrap();
    let aligned = store.load();
    assert_eq!(aligned.theme, "Dark");
    assert_eq!(aligned.ui_font_size(), 15.0);
    assert_eq!(aligned.font_size, 13.0);
    assert_eq!(aligned.text_font_family, "Microsoft YaHei UI");
    assert_eq!(aligned.monospace_font_family, "JetBrains Mono");
}

#[test]
fn save_validates_and_normalizes_all_known_fields() {
    let dir = tempdir().unwrap();
    let store = store_in(dir.path());
    let root = dir.path().join("workspace");
    fs::create_dir_all(root.join("src")).unwrap();
    let ownership_root = format!("{}\\layout\\..\\current", dir.path().display());
    let many_files: Vec<String> = (0..55)
        .map(|index| {
            dir.path()
                .join(format!("file-{index}.cs"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let mut open_files = vec![
        many_files[0].clone(),
        many_files[0].clone(),
        "   ".to_owned(),
    ];
    open_files.extend(many_files.iter().cloned());
    let recent: Vec<String> = (0..12)
        .map(|index| {
            dir.path()
                .join(format!("recent-{index}"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let mut settings = augit_infrastructure::settings::ApplicationSettings::default();
    settings.theme = "Purple".to_owned();
    settings.terminal_shell = "Unknown".to_owned();
    settings.terminal_custom_command = Some("   custom-shell.exe --login   ".to_owned());
    settings.text_font_size = Some(99.0);
    settings.font_size = 24.0;
    settings.monospace_font_family = "Consolas".to_owned();
    settings.window = WindowPlacementSettings {
        left: Some(f64::NAN),
        top: Some(120.0),
        width: 99_999.0,
        height: f64::INFINITY,
        is_maximized: true,
    };
    settings.tool_windows = ToolWindowLayoutSettings {
        workspace_root: Some(ownership_root.clone()),
        project_panel_width: Some(360.0),
        bottom_panel_height: Some(9000.0),
    };
    settings.open_files = open_files;
    settings.active_file = Some("not-open.cs".to_owned());
    settings.recent_workspaces = recent;
    store.save(&settings).unwrap();

    let actual = store.load();
    assert_eq!(actual.theme, "System");
    assert_eq!(actual.terminal_shell, "WindowsPowerShell");
    assert_eq!(
        actual.terminal_custom_command.as_deref(),
        Some("custom-shell.exe --login")
    );
    assert_eq!(actual.ui_font_size(), 40.0);
    assert_eq!(actual.font_size, 13.0);
    assert_eq!(actual.monospace_font_family, "JetBrains Mono");
    assert_eq!(actual.window.left, None);
    assert_eq!(actual.window.top, Some(120.0));
    assert_eq!(actual.window.width, 20_000.0);
    assert_eq!(actual.window.height, 760.0);
    assert!(actual.window.is_maximized);
    assert_eq!(
        actual.tool_windows.workspace_root.as_deref(),
        Some(dir.path().join("current").to_string_lossy().as_ref())
    );
    assert_eq!(actual.tool_windows.project_panel_width, Some(360.0));
    assert_eq!(actual.tool_windows.bottom_panel_height, Some(1200.0));
    assert_eq!(actual.open_files.len(), 50);
    assert_eq!(actual.open_files[0], many_files[0]);
    assert_eq!(actual.active_file, None);
    assert_eq!(actual.recent_workspaces.len(), 10);
    assert!(!store.settings_path().with_extension("json.tmp").exists());
    assert!(!Path::new(&format!("{}.tmp", store.settings_path().display())).exists());
}

#[test]
fn active_file_aligns_to_open_list_casing_and_null_layout_loads() {
    let dir = tempdir().unwrap();
    let store = store_in(dir.path());
    fs::write(
        store.settings_path(),
        r#"{"appearanceVersion":1,"toolWindows":null}"#,
    )
    .unwrap();
    let loaded = store.load();
    assert_eq!(loaded.tool_windows.project_panel_width, None);
    assert_eq!(loaded.tool_windows.workspace_root, None);

    let path = dir
        .path()
        .join("Docs/Product-Spec.md")
        .to_string_lossy()
        .into_owned();
    let mut settings = loaded;
    settings.open_files = vec![path.clone()];
    settings.active_file = Some(path.to_uppercase());
    store.save(&settings).unwrap();
    let actual = store.load();
    assert_eq!(actual.active_file.as_deref(), Some(path.as_str()));
}

#[test]
fn remember_workspace_dedups_tops_limits_and_clears_old_session_on_switch() {
    let dir = tempdir().unwrap();
    let store = store_in(dir.path());
    let previous = dir.path().join("previous");
    let current = dir.path().join("current");
    let third = dir.path().join("third");
    fs::create_dir_all(&previous).unwrap();
    fs::create_dir_all(&current).unwrap();
    fs::create_dir_all(&third).unwrap();
    let previous_file = previous.join("global.json");
    fs::write(&previous_file, "{}").unwrap();

    let mut initial = augit_infrastructure::settings::ApplicationSettings::default();
    initial.last_workspace = Some(previous.to_string_lossy().into_owned());
    initial.open_files = vec![previous_file.to_string_lossy().into_owned()];
    initial.active_file = Some(previous_file.to_string_lossy().into_owned());
    initial.expanded_directories = vec![previous.to_string_lossy().into_owned()];
    initial.tool_windows = ToolWindowLayoutSettings {
        workspace_root: None,
        project_panel_width: Some(500.0),
        bottom_panel_height: Some(400.0),
    };
    store.save(&initial).unwrap();

    store.remember_workspace(&current).unwrap();
    let switched = store.load();
    let current_text = current.to_string_lossy().into_owned();
    let previous_text = previous.to_string_lossy().into_owned();
    assert_eq!(
        switched.last_workspace.as_deref(),
        Some(current_text.as_str())
    );
    assert!(switched.open_files.is_empty());
    assert_eq!(switched.active_file, None);
    assert!(switched.expanded_directories.is_empty());
    assert_eq!(
        switched.tool_windows.workspace_root.as_deref(),
        Some(previous_text.as_str())
    );
    assert_eq!(switched.tool_windows.project_panel_width, Some(500.0));

    // 同一工作区重复记录只更新最近列表，不清空会话。
    let session = SessionUpdate {
        open_files: Some(vec!["package.json".to_owned()]),
        active_file: Some("package.json".to_owned()),
        expanded_directories: Some(vec!["src".to_owned()]),
    };
    let written = store.write_session(&current, &session).unwrap();
    assert_eq!(written.open_files, vec!["package.json"]);
    assert_eq!(written.expanded_directories.len(), 1);
    assert!(written.expanded_directories[0].ends_with("current\\src"));
    store.remember_workspace(&current).unwrap();
    let same = store.load();
    assert_eq!(same.open_files, vec!["package.json"]);
    assert_eq!(same.active_file.as_deref(), Some("package.json"));
    assert_eq!(same.expanded_directories.len(), 1);

    // 最近目录去重置顶且最多十个，不区分大小写。
    let workspaces: Vec<_> = (0..12)
        .map(|index| dir.path().join(format!("workspace-{index}")))
        .collect();
    let mut base = same;
    base.recent_workspaces = workspaces[..10]
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    store.save(&base).unwrap();
    store.remember_workspace(&workspaces[10]).unwrap();
    store
        .remember_workspace(Path::new(&workspaces[10].to_string_lossy().to_uppercase()))
        .unwrap();
    let recent = store.load().recent_workspaces;
    assert_eq!(recent.len(), 10);
    assert!(recent[0].eq_ignore_ascii_case(&workspaces[10].to_string_lossy()));
    assert_eq!(recent[9], workspaces[8].to_string_lossy());
    assert!(!Path::new(&format!("{}.tmp", store.settings_path().display())).exists());
}

#[test]
fn write_session_is_workspace_isolated_and_filters_expanded_directories() {
    let dir = tempdir().unwrap();
    let store = store_in(dir.path());
    let previous = dir.path().join("previous");
    let current = dir.path().join("current");
    let third = dir.path().join("third");
    for root in [&previous, &current, &third] {
        fs::create_dir_all(root.join("src")).unwrap();
    }
    let prev_file = previous.join("old.txt").to_string_lossy().into_owned();
    let mut settings = augit_infrastructure::settings::ApplicationSettings::default();
    settings.last_workspace = Some(previous.to_string_lossy().into_owned());
    settings.open_files = vec![prev_file.clone()];
    settings.active_file = Some(prev_file);
    settings.tool_windows = ToolWindowLayoutSettings {
        workspace_root: None,
        project_panel_width: Some(500.0),
        bottom_panel_height: Some(420.0),
    };
    store.save(&settings).unwrap();

    // 切到第三个工作区但这次不提供 openFiles：旧仓库会话也必须清空。
    store
        .write_session(
            &third,
            &SessionUpdate {
                open_files: None,
                active_file: None,
                expanded_directories: None,
            },
        )
        .unwrap();
    let after_switch = store.load();
    assert_eq!(
        after_switch.last_workspace.as_deref(),
        Some(third.to_string_lossy().as_ref())
    );
    assert!(after_switch.open_files.is_empty());
    assert_eq!(after_switch.active_file, None);
    assert!(after_switch.expanded_directories.is_empty());
    assert_eq!(
        after_switch.tool_windows.workspace_root.as_deref(),
        Some(previous.to_string_lossy().as_ref())
    );

    // 当前工作区的会话可写，越界展开目录被丢弃，相对目录还原为绝对路径。
    let src = current.join("src");
    let file = current.join("Program.cs").to_string_lossy().into_owned();
    let mut dirs = vec!["src".to_owned(), previous.to_string_lossy().into_owned()];
    dirs.extend((0..55).map(|index| format!("dir-{index}")));
    let written = store
        .write_session(
            &current,
            &SessionUpdate {
                open_files: Some(vec![file.to_uppercase(), file.clone(), file.clone()]),
                active_file: Some(file.to_uppercase()),
                expanded_directories: Some(dirs),
            },
        )
        .unwrap();
    assert_eq!(written.open_files, vec![file.to_uppercase()]);
    assert_eq!(
        written.active_file.as_deref(),
        Some(file.to_uppercase().as_str())
    );
    assert_eq!(written.expanded_directories[0], src.to_string_lossy());
    assert_eq!(written.expanded_directories.len(), 50);
    assert!(written.expanded_directories.iter().all(|path| path
        .to_lowercase()
        .starts_with(&current.to_string_lossy().to_lowercase())));
}

#[test]
fn workspace_settings_view_gates_session_and_layout() {
    let dir = tempdir().unwrap();
    let store = store_in(dir.path());
    let previous = dir.path().join("previous");
    let current = dir.path().join("current");
    fs::create_dir_all(previous.join("src")).unwrap();
    fs::create_dir_all(current.join("src")).unwrap();
    let current_file = current.join("package.json").to_string_lossy().into_owned();
    let previous_file = previous.join("old.txt").to_string_lossy().into_owned();
    let mut settings = augit_infrastructure::settings::ApplicationSettings::default();
    settings.theme = "Dark".to_owned();
    settings.text_font_size = Some(15.0);
    settings.last_workspace = Some(previous.to_string_lossy().into_owned());
    settings.open_files = vec![previous_file.clone()];
    settings.active_file = Some(previous_file.clone());
    settings.expanded_directories = vec![previous.join("src").to_string_lossy().into_owned()];
    settings.tool_windows = ToolWindowLayoutSettings {
        workspace_root: Some(current.to_string_lossy().into_owned()),
        project_panel_width: Some(360.0),
        bottom_panel_height: None,
    };
    store.save(&settings).unwrap();

    let current_view = store.read_settings(&current);
    assert_eq!(current_view.font_size, 15.0);
    assert_eq!(current_view.code_font_size, 13.0);
    assert_eq!(current_view.project_panel_width, Some(360.0));
    assert_eq!(current_view.bottom_panel_height, None);
    assert!(current_view.open_files.is_empty());
    assert_eq!(current_view.active_file, None);
    assert!(current_view.expanded_directories.is_empty());
    let current_json = serde_json::to_value(&current_view).unwrap();
    assert_eq!(
        current_json
            .get("projectPanelWidth")
            .and_then(|v| v.as_f64()),
        Some(360.0)
    );
    assert!(current_json.get("bottomPanelHeight").is_none());
    assert!(current_json.get("activeFile").is_none());

    let previous_view = store.read_settings(&previous);
    assert_eq!(previous_view.project_panel_width, None);
    assert_eq!(previous_view.open_files, vec![previous_file.clone()]);
    assert_eq!(
        previous_view.active_file.as_deref(),
        Some(previous_file.as_str())
    );
    assert_eq!(previous_view.expanded_directories, vec!["src"]);
    let previous_json = serde_json::to_value(&previous_view).unwrap();
    assert_eq!(
        previous_json.get("fontSize").and_then(|v| v.as_f64()),
        Some(15.0)
    );
    assert_eq!(
        previous_json.get("codeFontSize").and_then(|v| v.as_f64()),
        Some(13.0)
    );
    assert_eq!(previous_json.get("openFiles").unwrap()[0], previous_file);
    assert_eq!(previous_json.get("expandedDirectories").unwrap()[0], "src");

    // 同一工作区写入自己的会话；布局仍归 current，不改变旧会话工作区之外的数据。
    let current_file_value = current_file;
    store
        .write_session(
            &current,
            &SessionUpdate {
                open_files: Some(vec![current_file_value.clone()]),
                active_file: Some(current_file_value.clone()),
                expanded_directories: Some(vec!["src".to_owned()]),
            },
        )
        .unwrap();
    let saved = store.load();
    assert_eq!(
        saved.last_workspace.as_deref(),
        Some(current.to_string_lossy().as_ref())
    );
    assert_eq!(
        saved.tool_windows.workspace_root.as_deref(),
        Some(current.to_string_lossy().as_ref())
    );
    assert_eq!(saved.open_files, vec![current_file_value]);
    let view = store.read_settings(&current);
    assert_eq!(view.expanded_directories, vec!["src"]);
    assert_eq!(
        view.active_file.as_deref(),
        Some(saved.active_file.as_deref().unwrap())
    );
}

#[test]
fn window_placement_update_preserves_other_fields_and_uses_explicit_file() {
    let dir = tempdir().unwrap();
    let explicit = dir.path().join("local/Augit/settings.json");
    let store = SettingsStore::new(Some(explicit.clone()));
    assert_eq!(store.settings_path(), explicit.as_path());
    let mut initial = augit_infrastructure::settings::ApplicationSettings::default();
    initial.theme = "Dark".to_owned();
    initial.git_executable_path = Some(r"C:\git\git.exe".to_owned());
    initial.tool_windows.project_panel_width = Some(320.0);
    store.save(&initial).unwrap();

    store
        .update_window_placement(WindowPlacementSettings {
            left: Some(40.0),
            top: Some(40.0),
            width: 1300.0,
            height: 820.0,
            is_maximized: true,
        })
        .unwrap();
    let actual = SettingsStore::new(Some(explicit.clone())).load();
    assert_eq!(actual.theme, "Dark");
    assert_eq!(
        actual.git_executable_path.as_deref(),
        Some(r"C:\git\git.exe")
    );
    assert_eq!(actual.tool_windows.project_panel_width, Some(320.0));
    assert_eq!(actual.window.width, 1300.0);
    assert_eq!(actual.window.height, 820.0);
    assert_eq!(actual.window.left, Some(40.0));
    assert_eq!(actual.window.top, Some(40.0));
    assert!(actual.window.is_maximized);
    assert!(!Path::new(&format!("{}.tmp", explicit.display())).exists());

    // 显式更新可原子读改写。
    let updated = store
        .update(|current| {
            let mut next = current.clone();
            next.terminal_shell = "Custom".to_owned();
            next.terminal_custom_command = Some("  shell.exe  ".to_owned());
            next
        })
        .unwrap();
    assert_eq!(updated.terminal_shell, "Custom");
    assert_eq!(
        updated.terminal_custom_command.as_deref(),
        Some("shell.exe")
    );
    assert_eq!(updated.theme, "Dark");
}
