//! 文档读取的尺寸限制。

/// 文档读取和显示的尺寸限制。
///
/// 三档文本限制沿用现有规则：内容加载 20 MB、智能感知 2500 KB、预览 2500 KB。
/// 默认值同时也是最小值；目前没有登记任何按扩展名放大的限额，因此各档始终返回默认值。
pub struct DocumentLimits;

impl DocumentLimits {
    /// 内容加载上限（20 MB）。
    pub const DEFAULT_CONTENT_LOAD_BYTES: u64 = 20 * 1024 * 1024;
    /// 智能感知上限（2500 KB），Augit 当前不运行语言分析，保留供后续使用。
    pub const DEFAULT_INTELLISENSE_BYTES: u64 = 2500 * 1024;
    /// 预览上限（2500 KB）。
    pub const DEFAULT_PREVIEW_BYTES: u64 = 2500 * 1024;

    /// 冲突解决器读取文本的输入上限（10 MB）。
    pub const MAXIMUM_TEXT_BYTES: u64 = 10 * 1024 * 1024;
    /// 图片文件大小上限（25 MB）。
    pub const MAXIMUM_IMAGE_BYTES: u64 = 25 * 1024 * 1024;
    /// 图片解码后的像素总数上限（2500 万像素）。
    pub const MAXIMUM_IMAGE_PIXELS: u64 = 25_000_000;

    /// 返回路径对应扩展名的内容加载上限（字节）。
    pub fn content_load_limit(path: &str) -> u64 {
        limit_for(path, LimitKind::Content, Self::DEFAULT_CONTENT_LOAD_BYTES)
    }

    /// 返回路径对应扩展名的智能感知上限（字节）。
    pub fn intellisense_limit(path: &str) -> u64 {
        limit_for(
            path,
            LimitKind::Intellisense,
            Self::DEFAULT_INTELLISENSE_BYTES,
        )
    }

    /// 返回路径对应扩展名的只读预览上限（字节）。
    pub fn preview_limit(path: &str) -> u64 {
        limit_for(path, LimitKind::Preview, Self::DEFAULT_PREVIEW_BYTES)
    }
}

/// 按扩展名放大三档限制的登记表。当前 checkout 没有任何登记项，与既有行为一致。
const EXTENSION_LIMITS: &[(&str, LimitSet)] = &[];

#[derive(Clone, Copy)]
struct LimitSet {
    content: u64,
    intellisense: u64,
    preview: u64,
}

#[derive(Clone, Copy)]
enum LimitKind {
    Content,
    Intellisense,
    Preview,
}

fn limit_for(path: &str, kind: LimitKind, fallback: u64) -> u64 {
    let extension = extension_without_dot(path);
    if extension.is_empty() {
        return fallback;
    }
    let Some((_, limits)) = EXTENSION_LIMITS
        .iter()
        .find(|(registered, _)| registered.eq_ignore_ascii_case(extension))
    else {
        return fallback;
    };
    let configured = match kind {
        LimitKind::Content => limits.content,
        LimitKind::Intellisense => limits.intellisense,
        LimitKind::Preview => limits.preview,
    };
    // 默认值同时是最小值：登记得更小会被忽略，只能放大。
    configured.max(fallback)
}

fn extension_without_dot(path: &str) -> &str {
    if path.trim().is_empty() {
        return "";
    }
    let base = path.rsplit(['/', '\\']).next().unwrap_or("");
    match base.rfind('.') {
        Some(index) if index + 1 < base.len() => &base[index + 1..],
        _ => "",
    }
}
