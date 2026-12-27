//! 非 Git 领域规则：自然名称排序、工作区路径边界与目录项模型。

use augit_core::files::{NaturalNameComparer, WorkspaceEntry, WorkspacePathRules};
use std::cmp::Ordering;

#[test]
fn 自然排序不区分大小写并按数字值排序() {
    let mut names = vec!["file10", "File2", "file1"];
    names.sort_by(|left, right| NaturalNameComparer::compare(left, right));
    assert_eq!(names, ["file1", "File2", "file10"]);

    let mut names = vec![
        "a10.txt",
        "a2.txt",
        "a0002.txt",
        "A2.txt",
        "a1.txt",
        "a02.txt",
    ];
    names.sort_by(|left, right| NaturalNameComparer::compare(left, right));
    assert_eq!(
        names,
        [
            "a1.txt",
            "A2.txt",
            "a2.txt",
            "a02.txt",
            "a0002.txt",
            "a10.txt"
        ]
    );
}

#[test]
fn 自然排序处理大数前导零大小写平局与无数字名称() {
    let mut large = vec![
        "v9999999999999999999999999999",
        "v10000000000000000000000000000",
        "v9223372036854775808",
        "v9223372036854775807",
    ];
    large.sort_by(|left, right| NaturalNameComparer::compare(left, right));
    assert_eq!(
        large,
        [
            "v9223372036854775807",
            "v9223372036854775808",
            "v9999999999999999999999999999",
            "v10000000000000000000000000000",
        ]
    );

    // 同一忽略大小写文本与相同数字值时，原文序数比较决定先后（大写在前）。
    assert_eq!(
        NaturalNameComparer::compare("File2", "file2"),
        Ordering::Less
    );
    assert_eq!(
        NaturalNameComparer::compare("file2", "File2"),
        Ordering::Greater
    );
    assert_eq!(
        NaturalNameComparer::compare("file2", "file2"),
        Ordering::Equal
    );
    assert_eq!(
        NaturalNameComparer::compare("file01", "file1"),
        Ordering::Greater
    );
    assert_eq!(
        NaturalNameComparer::compare("file001", "file01"),
        Ordering::Greater
    );
    assert_eq!(
        NaturalNameComparer::compare("file", "file1"),
        Ordering::Less
    );
    assert_eq!(
        NaturalNameComparer::compare("file1", "filea"),
        Ordering::Less
    );
    assert_eq!(
        NaturalNameComparer::compare("filea", "file1"),
        Ordering::Greater
    );

    let mut mixed = vec!["b10", "a", "B2", "a1b", "a1a", "Z", "a01"];
    mixed.sort_by(|left, right| NaturalNameComparer::compare(left, right));
    assert_eq!(mixed, ["a", "a1a", "a1b", "a01", "B2", "b10", "Z"]);

    // 中文与增补字符在忽略大小写文本比较中保持确定的标量序。
    assert_eq!(NaturalNameComparer::compare("中2", "中10"), Ordering::Less);
    assert_eq!(NaturalNameComparer::compare("A😀", "a😀"), Ordering::Less);
}

#[test]
fn 路径规则拒绝仅共享前缀的相邻目录() {
    let root = "C:\\Users\\test\\AppData\\Local\\Temp\\AugitRoot";
    let sibling = format!("{root}Elsewhere");
    assert!(!WorkspacePathRules::is_within(root, &sibling));

    assert!(WorkspacePathRules::is_within(root, root));
    assert!(WorkspacePathRules::is_within(
        root,
        &format!("{root}\\src\\main.rs")
    ));
    assert!(WorkspacePathRules::is_within(
        root,
        "c:/users/TEST/appdata/local/temp/augitroot/README.md"
    ));
    assert!(WorkspacePathRules::is_within(
        root,
        &format!("{root}\\sub\\..\\src\\lib.rs")
    ));
    assert!(WorkspacePathRules::is_within(
        &format!("{root}\\"),
        &format!("{root}\\src")
    ));
    assert!(!WorkspacePathRules::is_within(
        root,
        &format!("{root}\\..\\Other")
    ));
    assert!(!WorkspacePathRules::is_within(root, "D:\\AugitRoot\\file"));
    assert!(!WorkspacePathRules::is_within(root, "relative\\file"));
    assert!(!WorkspacePathRules::is_within("", root));
    assert!(!WorkspacePathRules::is_within("   ", root));
}

#[test]
fn windows路径词法规范化处理分隔符上级目录盘符与unc() {
    assert_eq!(
        WorkspacePathRules::normalize_path("C:\\root\\..\\outside"),
        Some("C:\\outside".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::normalize_path("C:/root/./a/../b/"),
        Some("C:\\root\\b".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::normalize_path("c:\\root\\\\a\\..\\b"),
        Some("c:\\root\\b".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::normalize_path("C:\\..\\..\\x"),
        Some("C:\\x".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::normalize_path("C:\\.."),
        Some("C:\\".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::normalize_path("\\\\Server\\Share\\a\\..\\..\\b"),
        Some("\\\\Server\\Share\\b".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::normalize_path("//Server/Share/dir/file"),
        Some("\\\\Server\\Share\\dir\\file".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::normalize_path("\\\\?\\C:\\root\\..\\x"),
        Some("C:\\x".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::normalize_path("\\\\?\\UNC\\server\\share\\dir"),
        Some("\\\\server\\share\\dir".to_owned())
    );

    assert_eq!(WorkspacePathRules::normalize_path(""), None);
    assert_eq!(WorkspacePathRules::normalize_path("   "), None);
    assert_eq!(WorkspacePathRules::normalize_path("relative\\path"), None);
    assert_eq!(WorkspacePathRules::normalize_path("\\root\\x"), None);
    assert_eq!(WorkspacePathRules::normalize_path("C:relative"), None);
    assert_eq!(WorkspacePathRules::normalize_path("\\\\.\\C:\\x"), None);
    assert_eq!(WorkspacePathRules::normalize_path("\\\\server"), None);
    assert_eq!(WorkspacePathRules::normalize_path("C:\\bad\0path"), None);
}

#[test]
fn unc与盘符根目录边界正确() {
    assert!(WorkspacePathRules::is_within(
        "C:\\",
        "C:\\anything\\at\\all"
    ));
    assert!(WorkspacePathRules::is_within("C:\\", "c:/"));
    assert!(!WorkspacePathRules::is_within("C:\\", "D:\\file"));
    assert!(WorkspacePathRules::is_within(
        "\\\\server\\share",
        "\\\\SERVER\\SHARE\\dir\\file"
    ));
    assert!(!WorkspacePathRules::is_within(
        "\\\\server\\share",
        "\\\\server\\share2\\file"
    ));
    assert!(!WorkspacePathRules::is_within(
        "\\\\server\\share",
        "\\\\server\\other\\file"
    ));
}

#[test]
fn 判断隐藏git条目与原文件名规则一致() {
    for (path, expected) in [
        (".git", true),
        (".GIT", true),
        ("C:\\root\\.git", true),
        ("C:/root/.git", true),
        ("C:\\root\\.git\\config", false),
        ("\\\\server\\share\\.git", true),
        ("nested/.GiT", true),
        ("git", false),
        (".gitignore", false),
        ("C:\\root\\foo.git", false),
        ("C:\\root\\.git\\", false),
        ("C:/root/.git/", false),
        ("", false),
    ] {
        assert_eq!(
            WorkspacePathRules::is_hidden_git_entry(path),
            expected,
            "{path}"
        );
    }
}

#[test]
fn 去重过滤越界并限制为五十项() {
    let root = "C:\\Users\\test\\AppData\\Local\\Temp\\AugitRoot";
    let mut paths: Vec<String> = (0..60).map(|index| format!("{root}\\{index}")).collect();
    paths.push("C:\\Users\\test\\AppData\\Local\\Temp".to_owned());
    paths.push(format!("{root}Elsewhere\\sibling"));
    paths.push("   ".to_owned());
    paths.push("relative\\dir".to_owned());
    paths.push("C:\\Users\\test\\AppData\\Local\\Temp\\AugitRoot\\0".to_owned());
    paths.push("c:/users/TEST/appdata/local/temp/augitroot/0/".to_owned());
    // 前 50 个不同目录应先占满，后续合法路径不再进入。
    paths.push(format!("{root}\\duplicate-case"));
    paths.push(format!("{root}\\DUPLICATE-CASE"));

    let result = WorkspacePathRules::normalize_expanded_directories(root, &paths);
    assert_eq!(result.len(), 50);
    assert!(result
        .iter()
        .all(|path| WorkspacePathRules::is_within(root, path)));
    assert_eq!(result[0], format!("{root}\\0"));
    assert_eq!(result[49], format!("{root}\\49"));

    // 去重在截取 50 项之前生效，并保持首次出现顺序。
    let deduplicated = WorkspacePathRules::normalize_expanded_directories(
        root,
        [
            format!("{root}\\a"),
            format!("{root}\\A\\"),
            format!("{root}/a"),
            format!("{root}\\b"),
            format!("{root}\\a\\..\\b"),
        ],
    );
    assert_eq!(
        deduplicated,
        vec![format!("{root}\\a"), format!("{root}\\b")]
    );

    // 根自身视为位于工作区内；无效根或空输入安全返回空表。
    assert_eq!(
        WorkspacePathRules::normalize_expanded_directories(root, [format!("{root}\\..\\..")]),
        Vec::<String>::new()
    );
    assert_eq!(
        WorkspacePathRules::normalize_expanded_directories(root, [] as [&str; 0]),
        Vec::<String>::new()
    );
    assert_eq!(
        WorkspacePathRules::normalize_expanded_directories("relative", [format!("{root}\\a")]),
        Vec::<String>::new()
    );
}

#[test]
fn 相对路径解析校验绝对路径越界与字符边界() {
    let root = "C:\\Work\\AugitRoot";
    assert_eq!(
        WorkspacePathRules::resolve_relative(root, ""),
        Some(root.to_owned())
    );
    assert_eq!(
        WorkspacePathRules::resolve_relative(&format!("{root}\\"), ""),
        Some(root.to_owned())
    );
    assert_eq!(
        WorkspacePathRules::resolve_relative(root, "src/main.rs"),
        Some(format!("{root}\\src\\main.rs"))
    );
    assert_eq!(
        WorkspacePathRules::resolve_relative(root, "src\\nested\\..\\main.rs"),
        Some(format!("{root}\\src\\main.rs"))
    );
    assert_eq!(
        WorkspacePathRules::resolve_relative(root, "."),
        Some(root.to_owned())
    );
    assert_eq!(
        WorkspacePathRules::resolve_relative(root, "space name/中文.txt"),
        Some(format!("{root}\\space name\\中文.txt"))
    );

    for unsafe_relative in [
        "..\\outside.txt",
        "../outside.txt",
        "src\\..\\..\\outside.txt",
        "..\\AugitRootElsewhere\\file",
        "C:\\Windows\\System32\\drivers\\etc\\hosts",
        "C:/Windows/win.ini",
        "C:relative.txt",
        "\\Windows\\win.ini",
        "/etc/passwd",
        "\\\\server\\share\\file",
        "bad\0name",
    ] {
        assert_eq!(
            WorkspacePathRules::resolve_relative(root, unsafe_relative),
            None,
            "{unsafe_relative}"
        );
    }
    assert_eq!(WorkspacePathRules::resolve_relative("relative", "a"), None);
    assert_eq!(
        WorkspacePathRules::resolve_relative("C:\\", "Windows\\win.ini"),
        Some("C:\\Windows\\win.ini".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::resolve_relative("\\\\server\\share", "dir/file"),
        Some("\\\\server\\share\\dir\\file".to_owned())
    );

    assert_eq!(
        WorkspacePathRules::to_relative(root, root),
        Some(String::new())
    );
    assert_eq!(
        WorkspacePathRules::to_relative(root, &format!("{root}\\src\\main.rs")),
        Some("src/main.rs".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::to_relative(
            "c:/work/augitroot/",
            "C:\\Work\\AugitRoot\\中文\\file.txt"
        ),
        Some("中文/file.txt".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::to_relative(root, &format!("{root}Elsewhere\\x")),
        None
    );
    assert_eq!(
        WorkspacePathRules::to_relative(root, "D:\\Work\\AugitRoot\\x"),
        None
    );
    assert_eq!(
        WorkspacePathRules::to_relative("C:\\", "C:\\foo\\bar"),
        Some("foo/bar".to_owned())
    );
    assert_eq!(
        WorkspacePathRules::to_relative("\\\\server\\share", "\\\\server\\share\\a\\b"),
        Some("a/b".to_owned())
    );
}

#[test]
fn 工作区目录项字段与序列化名称匹配桥接协议() {
    let entry = WorkspaceEntry::new("src", "C:\\repo\\src", true, false, true);
    assert_eq!(entry.name, "src");
    assert_eq!(entry.full_path, "C:\\repo\\src");
    assert!(entry.is_directory);
    assert!(!entry.is_reparse_point);
    assert!(entry.can_expand);

    let value = serde_json::to_value(&entry).unwrap();
    assert_eq!(value["name"], "src");
    assert_eq!(value["fullPath"], "C:\\repo\\src");
    assert_eq!(value["isDirectory"], true);
    assert_eq!(value["isReparsePoint"], false);
    assert_eq!(value["canExpand"], true);
    let round_trip: WorkspaceEntry = serde_json::from_value(value).unwrap();
    assert_eq!(round_trip, entry);

    let link = WorkspaceEntry::new("link", "C:\\repo\\link", true, true, false);
    assert!(!link.can_expand);
    assert!(link.is_reparse_point);
}
