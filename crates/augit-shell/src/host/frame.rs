//! 无 caption 外壳窗口的边框命中与标题栏双击规则。

pub const HT_CLIENT: i32 = 1;
pub const HT_CAPTION: i32 = 2;
pub const HT_LEFT: i32 = 10;
pub const HT_RIGHT: i32 = 11;
pub const HT_TOP: i32 = 12;
pub const HT_TOPLEFT: i32 = 13;
pub const HT_TOPRIGHT: i32 = 14;
pub const HT_BOTTOM: i32 = 15;
pub const HT_BOTTOMLEFT: i32 = 16;
pub const HT_BOTTOMRIGHT: i32 = 17;

/// 边缘缩放抓取宽度（逻辑像素）。
pub const RESIZE_BORDER_LOGICAL: i32 = 8;
/// 高缩放下的物理像素下限。
pub const MINIMUM_RESIZE_BORDER: i32 = 4;

/// 物理像素矩形边界。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowFrameRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WindowFrameRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }
}

/// 缩放抓取宽度换算成物理像素。
pub fn resolve_resize_border(effective_dpi: i32) -> i32 {
    crate::host::sizing::scale_to_physical(RESIZE_BORDER_LOGICAL as f64, effective_dpi)
        .max(MINIMUM_RESIZE_BORDER)
}

/// 命中测试；坐标与窗口都是物理像素屏幕坐标，最大化时不返回缩放码。
pub fn hit_test(
    x: i32,
    y: i32,
    window: WindowFrameRect,
    effective_dpi: i32,
    maximized: bool,
) -> i32 {
    if maximized || window.right <= window.left || window.bottom <= window.top {
        return HT_CLIENT;
    }
    let border = resolve_resize_border(effective_dpi);
    let on_left = x < window.left + border;
    let on_right = x >= window.right - border;
    let on_top = y < window.top + border;
    let on_bottom = y >= window.bottom - border;
    match (on_top, on_bottom, on_left, on_right) {
        (true, _, true, _) => HT_TOPLEFT,
        (true, _, _, true) => HT_TOPRIGHT,
        (_, true, true, _) => HT_BOTTOMLEFT,
        (_, true, _, true) => HT_BOTTOMRIGHT,
        (_, _, true, _) => HT_LEFT,
        (_, _, _, true) => HT_RIGHT,
        (true, _, _, _) => HT_TOP,
        (_, true, _, _) => HT_BOTTOM,
        _ => HT_CLIENT,
    }
}

/// 最大化时的客户区矩形：工作区有效时使用工作区，否则退回显示器矩形。
pub fn maximized_client_rect(
    monitor: WindowFrameRect,
    work_area: WindowFrameRect,
) -> WindowFrameRect {
    if work_area.right > work_area.left && work_area.bottom > work_area.top {
        work_area
    } else {
        monitor
    }
}

/// 网页层报告的缩放边转换为命中码。
pub fn resize_code(edge: Option<&str>) -> i32 {
    match edge.map(str::to_lowercase).as_deref() {
        Some("left") => HT_LEFT,
        Some("right") => HT_RIGHT,
        Some("top") => HT_TOP,
        Some("bottom") => HT_BOTTOM,
        Some("topleft") => HT_TOPLEFT,
        Some("topright") => HT_TOPRIGHT,
        Some("bottomleft") => HT_BOTTOMLEFT,
        Some("bottomright") => HT_BOTTOMRIGHT,
        _ => 0,
    }
}

/// 标题栏空白处的第二次按下是否算双击。
#[allow(clippy::too_many_arguments)]
pub fn is_caption_double_click(
    previous_tick: i64,
    previous_x: i32,
    previous_y: i32,
    current_tick: i64,
    current_x: i32,
    current_y: i32,
    double_click_time: i32,
    tolerance_x: i32,
    tolerance_y: i32,
) -> bool {
    if previous_tick <= 0 {
        return false;
    }
    let Some(elapsed) = current_tick.checked_sub(previous_tick) else {
        return false;
    };
    if !(0..=i64::from(double_click_time)).contains(&elapsed) {
        return false;
    }
    let dx = (i64::from(current_x) - i64::from(previous_x)).abs();
    let dy = (i64::from(current_y) - i64::from(previous_y)).abs();
    dx <= i64::from(tolerance_x.max(1)) && dy <= i64::from(tolerance_y.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: WindowFrameRect = WindowFrameRect::new(100, 100, 1300, 800);

    #[test]
    fn edges_and_corners_hit_expected_codes() {
        assert_eq!(hit_test(102, 600, WINDOW, 96, false), HT_LEFT);
        assert_eq!(hit_test(1298, 600, WINDOW, 96, false), HT_RIGHT);
        assert_eq!(hit_test(700, 102, WINDOW, 96, false), HT_TOP);
        assert_eq!(hit_test(700, 798, WINDOW, 96, false), HT_BOTTOM);
        assert_eq!(hit_test(102, 102, WINDOW, 96, false), HT_TOPLEFT);
        assert_eq!(hit_test(1298, 102, WINDOW, 96, false), HT_TOPRIGHT);
        assert_eq!(hit_test(102, 798, WINDOW, 96, false), HT_BOTTOMLEFT);
        assert_eq!(hit_test(1298, 798, WINDOW, 96, false), HT_BOTTOMRIGHT);
        assert_eq!(hit_test(146, 300, WINDOW, 96, false), HT_CLIENT);
    }

    #[test]
    fn titlebar_controls_remain_client_area() {
        assert_eq!(hit_test(320, 300, WINDOW, 96, false), HT_CLIENT);
        assert_eq!(hit_test(1200, 140, WINDOW, 96, false), HT_CLIENT);
        assert_eq!(hit_test(700, 600, WINDOW, 96, false), HT_CLIENT);
    }

    #[test]
    fn maximized_window_has_no_resize_edges() {
        assert_eq!(hit_test(100, 100, WINDOW, 96, true), HT_CLIENT);
        assert_eq!(hit_test(1299, 799, WINDOW, 96, true), HT_CLIENT);
    }

    #[test]
    fn border_scales_with_dpi_with_minimum() {
        assert_eq!(resolve_resize_border(168), 14);
        assert_eq!(resolve_resize_border(252), 21);
        assert_eq!(hit_test(113, 300, WINDOW, 168, false), HT_LEFT);
        assert_eq!(hit_test(114, 300, WINDOW, 168, false), HT_CLIENT);
        assert_eq!(resolve_resize_border(1), MINIMUM_RESIZE_BORDER);
        assert_eq!(resolve_resize_border(0), MINIMUM_RESIZE_BORDER);
    }

    #[test]
    fn degenerate_rectangles_are_client() {
        assert_eq!(
            hit_test(0, 0, WindowFrameRect::new(10, 10, 10, 10), 96, false),
            HT_CLIENT
        );
        assert_eq!(
            hit_test(0, 0, WindowFrameRect::new(10, 10, 5, 10), 96, false),
            HT_CLIENT
        );
    }

    #[test]
    fn maximized_client_prefers_valid_work_area() {
        let monitor = WindowFrameRect::new(0, 0, 1920, 1080);
        let work = WindowFrameRect::new(0, 0, 1920, 1040);
        assert_eq!(maximized_client_rect(monitor, work), work);
        assert_eq!(
            maximized_client_rect(monitor, WindowFrameRect::default()),
            monitor
        );
        assert_eq!(
            maximized_client_rect(monitor, WindowFrameRect::new(5, 5, 5, 900)),
            monitor
        );
    }

    #[test]
    fn resize_edges_parse_case_insensitively() {
        assert_eq!(resize_code(Some("left")), HT_LEFT);
        assert_eq!(resize_code(Some("right")), HT_RIGHT);
        assert_eq!(resize_code(Some("top")), HT_TOP);
        assert_eq!(resize_code(Some("bottom")), HT_BOTTOM);
        assert_eq!(resize_code(Some("topleft")), HT_TOPLEFT);
        assert_eq!(resize_code(Some("topright")), HT_TOPRIGHT);
        assert_eq!(resize_code(Some("bottomleft")), HT_BOTTOMLEFT);
        assert_eq!(resize_code(Some("bottomright")), HT_BOTTOMRIGHT);
        assert_eq!(resize_code(Some("TopLeft")), HT_TOPLEFT);
        assert_eq!(resize_code(None), 0);
        assert_eq!(resize_code(Some("")), 0);
        assert_eq!(resize_code(Some("centre")), 0);
        assert_eq!(resize_code(Some("left ")), 0);
    }

    #[test]
    fn double_click_respects_time_and_distance() {
        assert!(is_caption_double_click(
            1000, 500, 300, 1200, 501, 302, 500, 2, 2
        ));
        assert!(is_caption_double_click(
            1000, 500, 300, 1500, 500, 300, 500, 2, 2
        ));
        assert!(!is_caption_double_click(
            1000, 500, 300, 1600, 500, 300, 500, 2, 2
        ));
        assert!(!is_caption_double_click(
            1000, 500, 300, 1200, 520, 300, 500, 2, 2
        ));
        assert!(!is_caption_double_click(
            1000, 500, 300, 1200, 500, 340, 500, 2, 2
        ));
        assert!(!is_caption_double_click(0, 0, 0, 1200, 500, 300, 500, 2, 2));
        assert!(is_caption_double_click(
            1000, 500, 300, 1200, 500, 300, 500, 0, 0
        ));
        assert!(!is_caption_double_click(
            1000, 500, 300, 1200, 505, 300, 500, 0, 0
        ));
        assert!(!is_caption_double_click(
            1200, 500, 300, 1000, 500, 300, 500, 2, 2
        ));
    }
}
