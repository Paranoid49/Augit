//! 非 Git 领域规则：文档分类、编码、限制、换行、图片尺寸、JSON 展示与读取结果模型。

use augit_core::documents::*;

fn utf16_bytes(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        });
    }
    bytes
}

fn utf32_bytes(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    for scalar in text.chars() {
        let value = scalar as u32;
        bytes.extend_from_slice(&if little_endian {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        });
    }
    bytes
}

fn with_prefix(prefix: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut bytes = prefix.to_vec();
    bytes.extend_from_slice(payload);
    bytes
}

#[test]
fn 按签名优先识别受支持图片() {
    let content = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    let result = DocumentClassifier::classify("错误扩展名.txt", &content);

    assert_eq!(result.kind, DocumentKind::Png);
    assert_eq!(result.type_name, "PNG 图片");
    assert!(result.is_supported_image());
    assert!(!result.is_text());
    assert_eq!(result.encoding_name(), "UTF-8");

    let jpeg = DocumentClassifier::classify("a.md", &[0xFF, 0xD8, 0xFF, 0x00]);
    assert_eq!(jpeg.kind, DocumentKind::Jpeg);
    assert_eq!(jpeg.type_name, "JPEG 图片");
    assert!(jpeg.is_supported_image());

    let bmp = DocumentClassifier::classify("a.json", b"BM");
    assert_eq!(bmp.kind, DocumentKind::Bmp);
    assert_eq!(bmp.type_name, "BMP 图片");
    assert!(bmp.is_supported_image());
}

#[test]
fn gif和webp只作为二进制文件() {
    for (file_name, signature, expected) in [
        ("sample.gif", "GIF89a".as_bytes(), DocumentKind::Gif),
        ("sample.gif", b"GIF87a", DocumentKind::Gif),
        ("sample.webp", b"RIFF0000WEBP", DocumentKind::WebP),
    ] {
        let result = DocumentClassifier::classify(file_name, signature);
        assert_eq!(result.kind, expected);
        assert!(!result.is_supported_image());
        assert!(!result.is_text());
    }

    let gif = DocumentClassifier::classify("a.gif", b"GIF89a");
    assert_eq!(gif.type_name, "GIF 二进制文件");
    let webp = DocumentClassifier::classify("a.webp", b"RIFF0000WEBP");
    assert_eq!(webp.type_name, "WebP 二进制文件");
    // 只有 RIFF 而没有 WEBP 标识时继续按普通文本判断。
    assert_eq!(
        DocumentClassifier::classify("a.webp", b"RIFF0000WAVE").kind,
        DocumentKind::Text
    );
    assert_eq!(
        DocumentClassifier::classify("a.webp", b"RIFF0000WEB").kind,
        DocumentKind::Text
    );
}

#[test]
fn 扩展名不能把二进制内容变成文本() {
    let content = [0x50, 0x4B, 0x03, 0x04, 0x00];
    let result = DocumentClassifier::classify("伪装.json", &content);
    assert_eq!(result.kind, DocumentKind::Binary);
    assert_eq!(result.type_name, "二进制文件");
}

#[test]
fn 已知二进制签名均优先于扩展名与文本() {
    for signature in [
        b"%PDF-1.7".as_slice(),
        &[0x50, 0x4B, 0x03, 0x04, 0x14, 0x00],
        &[0x4D, 0x5A, 0x90, 0x00],
        &[0x7F, 0x45, 0x4C, 0x46, 0x02, 0x01],
        &[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0x00],
        &[0x1F, 0x8B, 0x08, 0x00],
    ] {
        let result = DocumentClassifier::classify("伪装.md", signature);
        assert_eq!(result.kind, DocumentKind::Binary, "签名：{signature:?}");
    }
}

#[test]
fn 拒绝非法utf8并严格解码() {
    let result = DocumentClassifier::classify("文本.txt", &[0xC3, 0x28]);
    assert_eq!(result.kind, DocumentKind::InvalidUtf8);
    assert_eq!(result.type_name, "无效 UTF-8 文本");
    assert!(!result.is_text());

    for invalid in [
        vec![0xC0, 0xAF],
        vec![0xE0, 0x80, 0xAF],
        vec![0xED, 0xA0, 0x80],
        vec![0xF4, 0x90, 0x80, 0x80],
        vec![0xE4, 0xB8],
        vec![0x80],
    ] {
        assert!(!DocumentClassifier::is_valid_utf8(&invalid), "{invalid:?}");
        assert!(!DocumentClassifier::decode_utf8(&invalid).is_ok());
        assert_eq!(
            DocumentClassifier::classify("x.txt", &invalid).kind,
            DocumentKind::InvalidUtf8
        );
    }

    let error = DocumentClassifier::decode_utf8(&[b'a', b'b', 0xC3, 0x28]).unwrap_err();
    assert_eq!(error.encoding, DocumentTextEncoding::Utf8);
    assert_eq!(error.byte_offset, 2);
    assert!(error.to_string().contains("UTF-8"));
}

#[test]
fn 移除utf8bom且保留正文() {
    let content = [0xEF, 0xBB, 0xBF, 0xE4, 0xB8, 0xAD];
    assert_eq!(DocumentClassifier::decode_utf8(&content).unwrap(), "中");
    assert!(DocumentClassifier::is_valid_utf8(&content));
    assert_eq!(DocumentClassifier::decode_utf8(b"plain").unwrap(), "plain");

    let classification = DocumentClassifier::classify("a.json", &content);
    assert_eq!(classification.kind, DocumentKind::Json);
    assert_eq!(classification.text_encoding, DocumentTextEncoding::Utf8);
    assert_eq!(
        DocumentClassifier::decode_text(&content, &classification).unwrap(),
        "中"
    );
}

#[test]
fn 空内容与仅bom内容为文本() {
    assert_eq!(
        DocumentClassifier::classify("empty.txt", b"").kind,
        DocumentKind::Text
    );
    for bom in [
        &[0xEF, 0xBB, 0xBF][..],
        &[0xFF, 0xFE][..],
        &[0xFE, 0xFF][..],
        &[0xFF, 0xFE, 0x00, 0x00][..],
        &[0x00, 0x00, 0xFE, 0xFF][..],
    ] {
        let classification = DocumentClassifier::classify("only-bom.sql", bom);
        assert!(classification.is_text(), "{bom:?}");
        assert_eq!(
            DocumentClassifier::decode_text(bom, &classification).unwrap(),
            ""
        );
    }
}

#[test]
fn sql或未知扩展名的utf8文本可预览() {
    let content = "SELECT * FROM users;\n".as_bytes();
    let sql = DocumentClassifier::classify("R_2026_M1028_ops.sql", content);
    let unknown = DocumentClassifier::classify("script.unknown-ext", content);

    assert_eq!(sql.kind, DocumentKind::Text);
    assert_eq!(unknown.kind, DocumentKind::Text);
    assert_eq!(sql.text_encoding, DocumentTextEncoding::Utf8);
    assert_eq!(sql.type_name, "UTF-8 文本");
    assert_eq!(
        DocumentClassifier::decode_text(content, &sql).unwrap(),
        "SELECT * FROM users;\n"
    );
}

#[test]
fn utf16带bom的sql按文本预览() {
    let text = "-- 迁移脚本\r\nCREATE TABLE 用户 (id BIGINT);\r\n";
    let payload = utf16_bytes(text, true);
    let content = with_prefix(&[0xFF, 0xFE], &payload);
    let result = DocumentClassifier::classify("R_2026_M1028_ops.sql", &content);

    assert_eq!(result.kind, DocumentKind::Text);
    assert_eq!(result.text_encoding, DocumentTextEncoding::Utf16Le);
    assert_eq!(result.encoding_name(), "UTF-16 LE");
    assert_eq!(result.type_name, "UTF-16 LE 文本");
    assert_eq!(
        DocumentClassifier::decode_text(&content, &result).unwrap(),
        text
    );
}

#[test]
fn utf16无bom的sql按高置信度文本预览() {
    let text = "CREATE TABLE users (id BIGINT);\r\n";
    let content = utf16_bytes(text, true);
    let result = DocumentClassifier::classify("migration.sql", &content);

    assert_eq!(result.kind, DocumentKind::Text);
    assert_eq!(result.text_encoding, DocumentTextEncoding::Utf16Le);
    assert_eq!(
        DocumentClassifier::decode_text(&content, &result).unwrap(),
        text
    );
}

#[test]
fn utf16大端带bom也能预览() {
    let text = "SELECT 1;";
    let content = with_prefix(&[0xFE, 0xFF], &utf16_bytes(text, false));
    let result = DocumentClassifier::classify("query.unknown", &content);

    assert_eq!(result.kind, DocumentKind::Text);
    assert_eq!(result.text_encoding, DocumentTextEncoding::Utf16Be);
    assert_eq!(result.encoding_name(), "UTF-16 BE");
    assert_eq!(
        DocumentClassifier::decode_text(&content, &result).unwrap(),
        text
    );

    let bomless = utf16_bytes("SELECT 1;\r\nFROM dual;", false);
    let detected = DocumentClassifier::classify("migration.sql", &bomless);
    assert_eq!(detected.text_encoding, DocumentTextEncoding::Utf16Be);
    assert_eq!(
        DocumentClassifier::decode_text(&bomless, &detected).unwrap(),
        "SELECT 1;\r\nFROM dual;"
    );
}

#[test]
fn utf32大小端带bom可分类解码并支持增补字符() {
    let text = "中文😀\r\nSELECT 1;";
    for (little_endian, bom, expected) in [
        (
            true,
            &[0xFF, 0xFE, 0x00, 0x00][..],
            DocumentTextEncoding::Utf32Le,
        ),
        (
            false,
            &[0x00, 0x00, 0xFE, 0xFF][..],
            DocumentTextEncoding::Utf32Be,
        ),
    ] {
        let content = with_prefix(bom, &utf32_bytes(text, little_endian));
        let result = DocumentClassifier::classify("query.sql", &content);
        assert_eq!(result.kind, DocumentKind::Text);
        assert_eq!(result.text_encoding, expected);
        assert_eq!(
            DocumentClassifier::decode_text(&content, &result).unwrap(),
            text
        );
    }

    // UTF-32 的 BOM 优先于 UTF-16 LE 的前两字节；文件名扩展名仍决定 Markdown/JSON。
    let content = with_prefix(&[0xFF, 0xFE, 0x00, 0x00], &utf32_bytes("{}", true));
    let json = DocumentClassifier::classify("配置.JSON", &content);
    assert_eq!(json.kind, DocumentKind::Json);
    assert_eq!(json.text_encoding, DocumentTextEncoding::Utf32Le);
    assert_eq!(
        DocumentClassifier::decode_text(&content, &json).unwrap(),
        "{}"
    );
}

#[test]
fn 含nul的随机二进制仍不冒充文本() {
    let content = [0x00, 0x01, 0x02, 0x00, 0x03, 0x04, 0x00, 0x05];
    let result = DocumentClassifier::classify("payload.bin", &content);
    assert_eq!(result.kind, DocumentKind::Binary);
}

#[test]
fn 带bom控制字符或无bom低置信度的utf16仍按二进制() {
    // U+0001 是控制字符，不满足带 BOM 文本的可读条件；
    // 载荷中的 U+0000 也让大小端互换后的无 BOM 二次探测无法把它误认成文本。
    let control_le = [0xFF, 0xFE, 0x01, 0x00, 0x00, 0x00, 0x41, 0x00];
    assert_eq!(
        DocumentClassifier::classify("control.txt", &control_le).kind,
        DocumentKind::Binary
    );

    // 奇数长度且含 NUL、没有 BOM，不可能是高置信度 UTF-16。
    let odd = [0x41, 0x00, 0x42];
    assert_eq!(
        DocumentClassifier::classify("odd.txt", &odd).kind,
        DocumentKind::Binary
    );

    // 20 字节中仅有 1 个零字节，低于整数阈值 20 / 8 = 2。
    let mut sparse = [b'A'; 20];
    sparse[1] = 0;
    sparse[18] = 0xB8;
    assert_eq!(
        DocumentClassifier::classify("low-confidence.txt", &sparse).kind,
        DocumentKind::Binary
    );
}

#[test]
fn 有效文本按有限扩展名分类() {
    let content = "有效文本".as_bytes();
    for (file_name, expected, type_name) in [
        ("README.md", DocumentKind::Markdown, "Markdown 文本"),
        ("README.MARKDOWN", DocumentKind::Markdown, "Markdown 文本"),
        ("settings.JSON", DocumentKind::Json, "JSON 文本"),
        ("source.cs", DocumentKind::Text, "UTF-8 文本"),
        ("dir.json/README", DocumentKind::Text, "UTF-8 文本"),
        ("dir.name\\file.md", DocumentKind::Markdown, "Markdown 文本"),
        // 与 .NET Path.GetExtension 一致：仅有扩展名的隐藏文件和多个点仍取最后一段。
        (".json", DocumentKind::Json, "JSON 文本"),
        ("file.json.", DocumentKind::Text, "UTF-8 文本"),
        ("file.json.bak", DocumentKind::Text, "UTF-8 文本"),
    ] {
        let result = DocumentClassifier::classify(file_name, content);
        assert_eq!(result.kind, expected, "{file_name}");
        assert_eq!(result.type_name, type_name, "{file_name}");
        assert_eq!(result.text_encoding, DocumentTextEncoding::Utf8);
    }
}

#[test]
fn 文本编码严格拒绝非法代理项和无效标量() {
    let utf16_le = DocumentClassification::new(DocumentKind::Text, "UTF-16 LE 文本")
        .with_text_encoding(DocumentTextEncoding::Utf16Le);
    // 孤立高代理项。
    let high_only = [0x00, 0xD8];
    assert!(DocumentClassifier::decode_text(&high_only, &utf16_le).is_err());
    // 孤立低代理项。
    let low_only = [0x00, 0xDC];
    assert!(DocumentClassifier::decode_text(&low_only, &utf16_le).is_err());
    // 高代理项后接普通字符。
    let broken_pair = [0x00, 0xD8, 0x41, 0x00];
    assert!(DocumentClassifier::decode_text(&broken_pair, &utf16_le).is_err());
    // 奇数尾字节。
    let odd = [0x41, 0x00, 0x42];
    assert!(DocumentClassifier::decode_text(&odd, &utf16_le).is_err());
    // 合法代理对。
    let emoji = [0x3D, 0xD8, 0x00, 0xDE];
    assert_eq!(
        DocumentClassifier::decode_text(&emoji, &utf16_le).unwrap(),
        "😀"
    );

    let utf32_le = DocumentClassification::new(DocumentKind::Text, "UTF-32 LE 文本")
        .with_text_encoding(DocumentTextEncoding::Utf32Le);
    assert!(DocumentClassifier::decode_text(&0xD800u32.to_le_bytes(), &utf32_le).is_err());
    assert!(DocumentClassifier::decode_text(&0x0011_0000u32.to_le_bytes(), &utf32_le).is_err());
    assert!(DocumentClassifier::decode_text(&[0x41, 0, 0], &utf32_le).is_err());
    assert_eq!(
        DocumentClassifier::decode_text(&0x1F600u32.to_le_bytes(), &utf32_le).unwrap(),
        "😀"
    );
}

#[test]
fn 大文件预览前缀只截断到完整字符边界() {
    use DocumentClassifier as C;
    assert_eq!(C::complete_utf8_prefix_length(&[]), 0);
    assert_eq!(C::complete_utf8_prefix_length(b"abc"), 3);
    assert_eq!(C::complete_utf8_prefix_length(&[0xE4, 0xB8]), 0);
    assert_eq!(C::complete_utf8_prefix_length(&[b'A', 0xE4, 0xB8]), 1);
    assert_eq!(C::complete_utf8_prefix_length("中".as_bytes()), 3);
    assert_eq!(C::complete_utf8_prefix_length(&[b'A', 0xF0, 0x9F, 0x98]), 1);
    assert_eq!(
        C::complete_utf8_prefix_length(&[b'A', 0xF0, 0x9F, 0x98, 0x80]),
        5
    );
    // 与原实现一致：连续四字节以上都是续字节时最多回退三个，异常首字节保留。
    assert_eq!(C::complete_utf8_prefix_length(&[0x80]), 0);
    assert_eq!(C::complete_utf8_prefix_length(&[0x80, 0x80, 0x80]), 0);
    assert_eq!(C::complete_utf8_prefix_length(&[0x80, 0x80, 0x80, 0x80]), 4);

    assert_eq!(
        C::complete_text_prefix_length(&[1, 2, 3], DocumentTextEncoding::Utf16Le),
        2
    );
    assert_eq!(
        C::complete_text_prefix_length(&[1, 2, 3, 4, 5], DocumentTextEncoding::Utf16Be),
        4
    );
    assert_eq!(
        C::complete_text_prefix_length(&[1, 2, 3, 4, 5], DocumentTextEncoding::Utf32Le),
        4
    );
    assert_eq!(
        C::complete_text_prefix_length(&[1, 2, 3, 4, 5, 6, 7], DocumentTextEncoding::Utf32Be),
        4
    );
    let mut utf8_preview = b"ab".to_vec();
    utf8_preview.extend_from_slice("中".as_bytes());
    utf8_preview.pop();
    assert_eq!(
        C::complete_text_prefix_length(&utf8_preview, DocumentTextEncoding::Utf8),
        2
    );
}

#[test]
fn 文档限制默认值与上限准确() {
    assert_eq!(DocumentLimits::DEFAULT_CONTENT_LOAD_BYTES, 20_971_520);
    assert_eq!(DocumentLimits::DEFAULT_INTELLISENSE_BYTES, 2_560_000);
    assert_eq!(DocumentLimits::DEFAULT_PREVIEW_BYTES, 2_560_000);
    assert_eq!(DocumentLimits::MAXIMUM_TEXT_BYTES, 10_485_760);
    assert_eq!(DocumentLimits::MAXIMUM_IMAGE_BYTES, 26_214_400);
    assert_eq!(DocumentLimits::MAXIMUM_IMAGE_PIXELS, 25_000_000);

    for path in [
        "notes",
        "notes.txt",
        "notes.LOG",
        "",
        "  ",
        ".hidden",
        "dir\\noext",
    ] {
        assert_eq!(
            DocumentLimits::content_load_limit(path),
            DocumentLimits::DEFAULT_CONTENT_LOAD_BYTES,
            "{path}"
        );
        assert_eq!(
            DocumentLimits::intellisense_limit(path),
            DocumentLimits::DEFAULT_INTELLISENSE_BYTES,
            "{path}"
        );
        assert_eq!(
            DocumentLimits::preview_limit(path),
            DocumentLimits::DEFAULT_PREVIEW_BYTES,
            "{path}"
        );
    }
    assert!(
        DocumentLimits::preview_limit("notes.txt")
            <= DocumentLimits::content_load_limit("notes.txt")
    );
    assert!(
        DocumentLimits::intellisense_limit("notes.txt")
            <= DocumentLimits::content_load_limit("notes.txt")
    );
}

#[test]
fn 换行格式来自完整utf8内容且不改变输入() {
    for (text, expected) in [
        ("", DocumentLineEndings::None),
        ("中文😀", DocumentLineEndings::None),
        ("\n", DocumentLineEndings::Lf),
        ("一\n二\n", DocumentLineEndings::Lf),
        ("一\r\n二\r\n", DocumentLineEndings::CrLf),
        ("一\r二\r", DocumentLineEndings::Cr),
        ("一\r\n二\n", DocumentLineEndings::Mixed),
        ("一\n二\r\n", DocumentLineEndings::Mixed),
        ("一\r二\n", DocumentLineEndings::Mixed),
        ("一\r\n\r", DocumentLineEndings::Mixed),
        ("\u{FEFF}一\r\n二", DocumentLineEndings::CrLf),
        ("\n\r", DocumentLineEndings::Mixed),
        ("\r\n\n", DocumentLineEndings::Mixed),
    ] {
        let content = text.as_bytes();
        assert_eq!(
            DocumentLineEndingDetector::detect(content),
            expected,
            "{text:?}"
        );
        assert_eq!(
            DocumentLineEndingDetector::detect_utf8(content),
            expected,
            "{text:?}"
        );
        assert_eq!(
            DocumentLineEndingDetector::detect_text(text),
            expected,
            "{text:?}"
        );
        assert_eq!(std::str::from_utf8(content).unwrap(), text);
    }
    assert_eq!(DocumentLineEndings::default(), DocumentLineEndings::Unknown);
    assert_eq!(DocumentLineEndings::CrLf.as_str(), "CrLf");
}

#[test]
fn 读取png尺寸且避免像素乘法溢出() {
    let content = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x13, 0x88, 0x00, 0x00, 0x13, 0x88,
    ];
    let dimensions = ImageDimensionsReader::try_read(DocumentKind::Png, &content).unwrap();
    assert_eq!(dimensions.width, 5000);
    assert_eq!(dimensions.height, 5000);
    assert_eq!(dimensions.pixel_count(), 25_000_000);
    assert!(dimensions.pixel_count() <= DocumentLimits::MAXIMUM_IMAGE_PIXELS);

    let mut huge = content;
    huge[16..20].copy_from_slice(&i32::MAX.to_be_bytes());
    huge[20..24].copy_from_slice(&i32::MAX.to_be_bytes());
    let huge_dimensions = ImageDimensionsReader::try_read(DocumentKind::Png, &huge).unwrap();
    assert_eq!(
        huge_dimensions.pixel_count(),
        4_611_686_014_132_420_609,
        "像素总数必须使用 64 位计算"
    );
}

#[test]
fn 无效png与不支持尺寸的类型被拒绝() {
    assert!(ImageDimensionsReader::try_read(DocumentKind::Png, &[0; 23]).is_none());
    let mut zero = [0u8; 24];
    zero[16..20].copy_from_slice(&0i32.to_be_bytes());
    zero[20..24].copy_from_slice(&1i32.to_be_bytes());
    assert!(ImageDimensionsReader::try_read(DocumentKind::Png, &zero).is_none());
    let mut negative = [0u8; 24];
    negative[16..20].copy_from_slice(&1i32.to_be_bytes());
    negative[20..24].copy_from_slice(&(-1i32).to_be_bytes());
    assert!(ImageDimensionsReader::try_read(DocumentKind::Png, &negative).is_none());

    for kind in [
        DocumentKind::Gif,
        DocumentKind::WebP,
        DocumentKind::Text,
        DocumentKind::Binary,
    ] {
        assert!(ImageDimensionsReader::try_read(kind, &[0; 64]).is_none());
    }
}

#[test]
fn 读取bmp尺寸并拒绝无效高度() {
    let invalid = [0u8; 26];
    assert!(ImageDimensionsReader::try_read(DocumentKind::Bmp, &invalid).is_none());

    let mut content = [0u8; 26];
    content[..2].copy_from_slice(b"BM");
    content[18..22].copy_from_slice(&1920i32.to_le_bytes());
    content[22..26].copy_from_slice(&1080i32.to_le_bytes());
    let dimensions = ImageDimensionsReader::try_read(DocumentKind::Bmp, &content).unwrap();
    assert_eq!((dimensions.width, dimensions.height), (1920, 1080));

    // 负高度表示自上而下存储，读取绝对高度。
    content[18..22].copy_from_slice(&100i32.to_le_bytes());
    content[22..26].copy_from_slice(&(-50i32).to_le_bytes());
    let top_down = ImageDimensionsReader::try_read(DocumentKind::Bmp, &content).unwrap();
    assert_eq!((top_down.width, top_down.height), (100, 50));

    content[22..26].copy_from_slice(&i32::MIN.to_le_bytes());
    assert!(ImageDimensionsReader::try_read(DocumentKind::Bmp, &content).is_none());
    content[22..26].copy_from_slice(&50i32.to_le_bytes());
    content[18..22].copy_from_slice(&(-1i32).to_le_bytes());
    assert!(ImageDimensionsReader::try_read(DocumentKind::Bmp, &content).is_none());
    assert!(ImageDimensionsReader::try_read(DocumentKind::Bmp, &content[..25]).is_none());
}

fn sample_jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8];
    // 一个填充字节的 APP0 段，用来验证扫描跳过长度的过程。
    bytes.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x04, 0xFF, 0xAA]);
    bytes.extend_from_slice(&[0xFF, 0xFF, 0xC0, 0x00, 0x08, 0x08]);
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&[0x01]);
    bytes.extend_from_slice(&[0xFF, 0xD9]);
    bytes
}

#[test]
fn 读取jpeg的sof尺寸并拒绝截断或零尺寸() {
    let jpeg = sample_jpeg(1920, 1080);
    let dimensions = ImageDimensionsReader::try_read(DocumentKind::Jpeg, &jpeg).unwrap();
    assert_eq!((dimensions.width, dimensions.height), (1920, 1080));

    // 帧头之前的重启标记、无长度的 EOI/SOI 被跳过；多字节填充 FF 也正确跳过。
    let mut with_restart = vec![0xFF, 0xD8, 0xFF, 0xD0, 0xFF, 0xD9];
    with_restart.extend_from_slice(&jpeg[2..]);
    let restart_dimensions =
        ImageDimensionsReader::try_read(DocumentKind::Jpeg, &with_restart).unwrap();
    assert_eq!(
        (restart_dimensions.width, restart_dimensions.height),
        (1920, 1080)
    );

    assert!(ImageDimensionsReader::try_read(DocumentKind::Jpeg, &jpeg[..10]).is_none());
    let mut zero = jpeg.clone();
    // 清掉宽度高字节，使解码宽度为 0。
    let sof_width = zero.len() - 5;
    zero[sof_width] = 0;
    zero[sof_width + 1] = 0;
    assert!(ImageDimensionsReader::try_read(DocumentKind::Jpeg, &zero).is_none());

    // 段长度越过内容末尾时停止，不越界读取。
    let mut malformed = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x20, 0x08];
    assert!(ImageDimensionsReader::try_read(DocumentKind::Jpeg, &malformed).is_none());
    malformed.truncate(4);
    assert!(ImageDimensionsReader::try_read(DocumentKind::Jpeg, &malformed).is_none());
    assert!(ImageDimensionsReader::try_read(DocumentKind::Jpeg, b"not a jpeg").is_none());
}

#[test]
fn json使用两空格并保持属性顺序() {
    let result = JsonDisplayFormatter::format("{\"后\":1,\"前\":2}");
    assert!(result.is_valid);
    assert_eq!(result.error_line, None);
    assert_eq!(result.error_column, None);
    assert_eq!(
        result.display_text.replace("\r\n", "\n"),
        "{\n  \"后\": 1,\n  \"前\": 2\n}"
    );

    let nested = JsonDisplayFormatter::format(
        "{ \"b\" : 1 , \"a\" : [ true , false , null ] , \"empty\": {} }",
    );
    assert!(nested.is_valid);
    assert_eq!(
        nested.display_text,
        "{\n  \"b\": 1,\n  \"a\": [\n    true,\n    false,\n    null\n  ],\n  \"empty\": {}\n}"
    );
    assert_eq!(JsonDisplayFormatter::format(" [ ] ").display_text, "[]");
    assert_eq!(JsonDisplayFormatter::format("{}").display_text, "{}");
    assert_eq!(JsonDisplayFormatter::format("true").display_text, "true");
    assert_eq!(JsonDisplayFormatter::format(" null ").display_text, "null");
}

#[test]
fn json保留数字原文重复键和字符串转义() {
    let numeric = JsonDisplayFormatter::format(
        "{\"neg\":-0,\"decimal\":1.2300,\"exp\":1E+3,\"huge\":1e400,\"int\":123456789012345678901234567890}",
    );
    assert!(numeric.is_valid);
    assert!(numeric.display_text.contains("\"neg\": -0"));
    assert!(numeric.display_text.contains("\"decimal\": 1.2300"));
    assert!(numeric.display_text.contains("\"exp\": 1E+3"));
    assert!(numeric.display_text.contains("\"huge\": 1e400"));
    assert!(numeric
        .display_text
        .contains("\"int\": 123456789012345678901234567890"));

    let duplicates = JsonDisplayFormatter::format("{\"a\":1,\"a\":2}");
    assert_eq!(duplicates.display_text, "{\n  \"a\": 1,\n  \"a\": 2\n}");

    let strings = JsonDisplayFormatter::format(
        r#"{"\u4e2d\u6587":"a\/b <>&'","emoji":"\uD83D\uDE00","ctrl":"\b\f\n\r\t\u0000\u001f\u007f\u0085\u2028\uFEFF"}"#,
    );
    assert!(strings.is_valid, "{strings:?}");
    assert!(
        strings.display_text.contains("\"中文\": \"a/b <>&'\""),
        "{}",
        strings.display_text
    );
    assert!(strings.display_text.contains("\"emoji\": \"😀\""));
    assert!(strings
        .display_text
        .contains(r#""ctrl": "\b\f\n\r\t\u0000\u001F\u007F\u0085\u2028\uFEFF""#));
    assert!(!strings.display_text.ends_with('\n'));
}

#[test]
fn 拒绝非严格json并保留原文() {
    for source in [
        "{\"a\":1,}",
        "{//注释\n\"a\":1}",
        "{\"a\":1 /* 注释 */}",
        "[1,]",
        "{'a':1}",
        "{a:1}",
        "{NaN:1}",
        "NaN",
        "Infinity",
        "+1",
        ".1",
        "01",
        "1.",
        "1e",
        "1e+",
        "\"a\nb\"",
        "\"\\x20\"",
        "\"\\u12\"",
        "{\"a\":1 \"b\":2}",
        "{\"a\" 1}",
        "[1 2]",
        "true false",
        "\u{FEFF}{\"a\":1}",
        "{\"a\":1} trailing",
        "\"unterminated",
        "[",
        "{",
        "{\"a\":",
        "{\"a\":1,",
    ] {
        let result = JsonDisplayFormatter::format(source);
        assert!(!result.is_valid, "应拒绝：{source:?}");
        assert_eq!(result.display_text, source, "错误时必须原样返回");
        assert!(
            result.error_line.is_some_and(|line| line >= 1),
            "{source:?}"
        );
        assert!(
            result.error_column.is_some_and(|column| column >= 1),
            "{source:?}"
        );
    }

    for source in [r#""\uD800""#, r#""\uDC00""#, r#""\uD800\uD800""#] {
        let result = JsonDisplayFormatter::format(source);
        assert!(!result.is_valid, "{source}");
        assert_eq!(result.display_text, source);
        assert_eq!(result.error_line, Some(1));
        assert_eq!(result.error_column, Some(1));
    }
}

#[test]
fn json错误行列从一开始并按unicode标量计列() {
    for (source, line, column) in [
        ("{\"a\":}", 1, 6),
        ("{\"中文\":}", 1, 7),
        ("{\"😀\":}", 1, 6),
        ("{\n  \"中文\":}\n", 2, 8),
        ("{\r\n  \"😀\":}\r\n", 2, 7),
        ("{\"中文\":", 1, 7),
        ("{\n", 2, 1),
        ("", 1, 1),
        ("   ", 1, 4),
        ("\n\n  ", 3, 3),
        ("{\"a\":1,}", 1, 8),
        ("[1,]", 1, 4),
        ("[1 2]", 1, 4),
        ("{\n  \"a\": 1,\n  \"b\": [1, 2,]\n}", 3, 14),
        ("{\n  \"a\": \"\\uD800\"\n}", 1, 1),
        // 组合附加符号、代理对、中文均为一个 Unicode 标量列。
        ("{\"e\u{0301}中文😀\":}", 1, 10),
        // 以下位置与 System.Text.Json 的 0 起始字节位置换算结果逐项对齐。
        ("01", 1, 2),
        ("+1", 1, 1),
        (".1", 1, 1),
        ("1.", 1, 3),
        ("1e", 1, 3),
        ("1e+", 1, 4),
        ("NaN", 1, 1),
        ("-Infinity", 1, 2),
        ("'a'", 1, 1),
        ("\"a\nb\"", 1, 3),
        ("\"\\x20\"", 1, 3),
        ("\"\\u12\"", 1, 6),
        ("{\"a\":1 \"b\":2}", 1, 8),
        ("{\"a\" 1}", 1, 6),
        ("{a:1}", 1, 2),
        ("[1 2]", 1, 4),
        ("[1,]", 1, 4),
        ("[,1]", 1, 2),
        ("true false", 1, 6),
        ("truefalse", 1, 5),
        ("//x\n1", 1, 1),
        ("{\"a\":1} x", 1, 9),
        ("{\"a\":1}{", 1, 8),
        ("\"unterminated", 1, 14),
        ("[", 1, 2),
        ("{", 1, 2),
        ("{\"a\"", 1, 5),
        ("{\"a\":", 1, 6),
        ("{\"a\":1,", 1, 7),
        ("[1,", 1, 3),
        ("{\"a\":1,   ", 1, 11),
        ("[1,   ", 1, 7),
        ("{\"a\":1,\n", 2, 1),
        ("tru", 1, 4),
        ("nul", 1, 4),
    ] {
        let result = JsonDisplayFormatter::format(source);
        assert!(!result.is_valid, "{source:?}");
        assert_eq!(result.error_line, Some(line), "{source:?}");
        assert_eq!(result.error_column, Some(column), "{source:?}");
        assert_eq!(result.display_text, source);
    }
}

#[test]
fn json严格最大嵌套深度为六十四() {
    let ok = format!("{}{}", "[".repeat(64), "]".repeat(64));
    let parsed = JsonDisplayFormatter::format(&ok);
    assert!(parsed.is_valid, "{parsed:?}");
    let too_deep = format!("{}{}", "[".repeat(65), "]".repeat(65));
    let rejected = JsonDisplayFormatter::format(&too_deep);
    assert!(!rejected.is_valid);
    assert_eq!(rejected.display_text, too_deep);
    assert_eq!(rejected.error_column, Some(65));
}

#[test]
fn 文档读取状态与结果模型保留语义及序列化名称() {
    assert_eq!(DocumentReadStatus::TextReady.as_str(), "TextReady");
    assert_eq!(DocumentReadStatus::BinarySummary.as_str(), "BinarySummary");
    assert_eq!(DocumentReadStatus::TextPreview.as_str(), "TextPreview");
    assert_eq!(DocumentReadStatus::UnsafeTarget.as_str(), "UnsafeTarget");

    let result = DocumentReadResult {
        status: DocumentReadStatus::TextReady,
        requested_path: "C:\\root\\note.txt".to_owned(),
        resolved_path: "C:\\root\\note.txt".to_owned(),
        classification: DocumentClassification::new(DocumentKind::Text, "UTF-8 文本"),
        file_size: 3,
        text: Some("abc".to_owned()),
        pixel_width: None,
        pixel_height: None,
        message: String::new(),
        line_endings: DocumentLineEndings::None,
        preview_bytes: None,
    };
    assert!(result.can_open_externally());
    let value = serde_json::to_value(&result).unwrap();
    assert_eq!(value["status"], "TextReady");
    assert_eq!(value["requestedPath"], "C:\\root\\note.txt");
    assert_eq!(value["classification"]["kind"], "Text");
    assert_eq!(value["classification"]["typeName"], "UTF-8 文本");
    assert_eq!(value["classification"]["textEncoding"], "Utf8");
    assert_eq!(value["fileSize"], 3);
    assert_eq!(value["lineEndings"], "None");
    assert_eq!(value["previewBytes"], serde_json::Value::Null);
    let round_trip: DocumentReadResult = serde_json::from_value(value).unwrap();
    assert_eq!(round_trip, result);

    let missing = DocumentReadResult {
        status: DocumentReadStatus::Missing,
        requested_path: "gone.txt".to_owned(),
        resolved_path: "gone.txt".to_owned(),
        classification: DocumentClassification::unknown(),
        file_size: 0,
        text: None,
        pixel_width: None,
        pixel_height: None,
        message: "文件已被删除、重命名或替换。".to_owned(),
        line_endings: DocumentLineEndings::Unknown,
        preview_bytes: None,
    };
    assert!(!missing.can_open_externally());
    assert_eq!(missing.classification.kind, DocumentKind::Binary);
    assert_eq!(missing.classification.type_name, "未知文件");

    let preview = DocumentReadResult {
        status: DocumentReadStatus::TextPreview,
        requested_path: "big.sql".to_owned(),
        resolved_path: "big.sql".to_owned(),
        classification: DocumentClassification::new(DocumentKind::Text, "UTF-16 LE 文本")
            .with_text_encoding(DocumentTextEncoding::Utf16Le),
        file_size: 30_000_000,
        text: Some("-- preview".to_owned()),
        pixel_width: None,
        pixel_height: None,
        message: "只读预览".to_owned(),
        line_endings: DocumentLineEndings::Lf,
        preview_bytes: Some(DocumentLimits::DEFAULT_PREVIEW_BYTES),
    };
    assert_eq!(preview.classification.encoding_name(), "UTF-16 LE");
    assert_eq!(
        serde_json::to_value(&preview).unwrap()["previewBytes"],
        DocumentLimits::DEFAULT_PREVIEW_BYTES
    );

    // 旧状态仍可被桥接或持久化数据反序列化。
    let legacy: DocumentReadStatus = serde_json::from_str("\"TextTooLarge\"").unwrap();
    assert_eq!(legacy, DocumentReadStatus::TextTooLarge);
    let preview_status: DocumentReadStatus = serde_json::from_str("\"TextPreview\"").unwrap();
    assert_eq!(preview_status, DocumentReadStatus::TextPreview);
}
