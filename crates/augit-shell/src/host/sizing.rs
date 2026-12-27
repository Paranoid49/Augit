//! 外壳窗口的逻辑尺寸、DPI 与跨显示器摆放换算。

use crate::host::frame::WindowFrameRect;

pub const DEFAULT_LOGICAL_WIDTH: i32 = 1180;
pub const DEFAULT_LOGICAL_HEIGHT: i32 = 760;
pub const MINIMUM_LOGICAL_WIDTH: i32 = 1024;
pub const MINIMUM_LOGICAL_HEIGHT: i32 = 640;
pub const BASELINE_DPI: i32 = 96;
pub const DEFAULT_WINDOW_X: i32 = 80;
pub const DEFAULT_WINDOW_Y: i32 = 80;
pub const TITLE_BAR_PROBE_X: i32 = 80;
pub const TITLE_BAR_PROBE_Y: i32 = 20;

/// 窗口的物理像素尺寸。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhysicalSize {
    pub width: i32,
    pub height: i32,
}

/// 窗口的物理像素摆放。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub is_maximized: bool,
}

/// 设置文件里恢复的窗口摆放；尺寸与位置都是逻辑单位。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedPlacement {
    pub left: Option<f64>,
    pub top: Option<f64>,
    pub width: f64,
    pub height: f64,
    pub is_maximized: bool,
}

impl Default for SavedPlacement {
    fn default() -> Self {
        Self {
            left: None,
            top: None,
            width: DEFAULT_LOGICAL_WIDTH as f64,
            height: DEFAULT_LOGICAL_HEIGHT as f64,
            is_maximized: false,
        }
    }
}

/// 启动时候选显示器的物理边界、工作区与有效 DPI。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MonitorCandidate {
    pub monitor: WindowFrameRect,
    pub work: WindowFrameRect,
    pub dpi: i32,
}

/// 所有显示器并集的虚拟屏幕。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VirtualScreen {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// C# `Math.Round(double)` 默认的银行家舍入。
pub fn round_ties_even(value: f64) -> f64 {
    value.round_ties_even()
}

/// 生效 DPI：显式 `--dpi` 优先，其次 `--pixel-exact`，否则系统 DPI（失败退化到 96）。
pub fn resolve_effective_dpi(override_dpi: Option<i32>, pixel_exact: bool, system_dpi: i32) -> i32 {
    if let Some(dpi) = override_dpi {
        return dpi;
    }
    if pixel_exact {
        return BASELINE_DPI;
    }
    if system_dpi > 0 {
        system_dpi
    } else {
        BASELINE_DPI
    }
}

/// 逻辑尺寸换算成物理像素。
pub fn scale_to_physical(logical: f64, dpi: i32) -> i32 {
    round_ties_even(logical * f64::from(dpi) / f64::from(BASELINE_DPI)) as i32
}

/// 收敛到工作区尺寸；工作区无效（<=0）时不收敛。
pub fn fit_to_work_area(physical: i32, work_area: i32) -> i32 {
    if work_area > 0 && physical > work_area {
        work_area
    } else {
        physical
    }
}

/// 初始窗口的物理尺寸：按生效 DPI 换算后收敛到工作区。
pub fn initial_window(
    logical_width: i32,
    logical_height: i32,
    effective_dpi: i32,
    work_width: i32,
    work_height: i32,
) -> PhysicalSize {
    PhysicalSize {
        width: fit_to_work_area(
            scale_to_physical(logical_width as f64, effective_dpi),
            work_width,
        ),
        height: fit_to_work_area(
            scale_to_physical(logical_height as f64, effective_dpi),
            work_height,
        ),
    }
}

/// 最小窗口的物理尺寸，同样收敛到工作区。
pub fn minimum_window(effective_dpi: i32, work_width: i32, work_height: i32) -> PhysicalSize {
    initial_window(
        MINIMUM_LOGICAL_WIDTH,
        MINIMUM_LOGICAL_HEIGHT,
        effective_dpi,
        work_width,
        work_height,
    )
}

/// 恢复的逻辑尺寸：有限值优先，但不得低于布局下限；非法值回退默认值。
pub fn resolve_logical_dimension(saved: Option<f64>, fallback: i32, minimum: i32) -> i32 {
    match saved {
        Some(value) if value.is_finite() => (round_ties_even(value) as i32).max(minimum),
        _ => fallback,
    }
}

/// 物理像素换算回逻辑单位。
pub fn to_logical(physical: i32, dpi: i32) -> f64 {
    if dpi > 0 {
        f64::from(physical) * f64::from(BASELINE_DPI) / f64::from(dpi)
    } else {
        f64::from(physical)
    }
}

/// 跨显示器 DPI 变化时保持逻辑尺寸。
pub fn scale_for_dpi_change(
    physical_width: i32,
    physical_height: i32,
    previous_dpi: i32,
    current_dpi: i32,
) -> PhysicalSize {
    if physical_width <= 0 || physical_height <= 0 || previous_dpi <= 0 || current_dpi <= 0 {
        return PhysicalSize {
            width: physical_width,
            height: physical_height,
        };
    }
    PhysicalSize {
        width: scale_to_physical(to_logical(physical_width, previous_dpi), current_dpi),
        height: scale_to_physical(to_logical(physical_height, previous_dpi), current_dpi),
    }
}

/// 标题栏探针点至少落在虚拟屏幕内，避免恢复到不可见位置。
pub fn is_title_bar_reachable(x: i32, y: i32, screen: VirtualScreen) -> bool {
    if screen.width <= 0 || screen.height <= 0 {
        return true;
    }
    let probe_x = x.saturating_add(TITLE_BAR_PROBE_X);
    let probe_y = y.saturating_add(TITLE_BAR_PROBE_Y);
    probe_x >= screen.x
        && probe_x < screen.x.saturating_add(screen.width)
        && probe_y >= screen.y
        && probe_y < screen.y.saturating_add(screen.height)
}

/// 用每块显示器自己的 DPI 解释保存的逻辑坐标，选出保存位置所属显示器。
pub fn try_select_startup_monitor(
    saved_left: Option<f64>,
    saved_top: Option<f64>,
    monitors: &[MonitorCandidate],
    screen: VirtualScreen,
) -> Option<MonitorCandidate> {
    let (left, top) = (saved_left?, saved_top?);
    if !left.is_finite() || !top.is_finite() {
        return None;
    }
    for monitor in monitors {
        if monitor.dpi <= 0 {
            continue;
        }
        let candidate_x = scale_to_physical(left, monitor.dpi);
        let candidate_y = scale_to_physical(top, monitor.dpi);
        if candidate_x < monitor.monitor.left
            || candidate_x >= monitor.monitor.right
            || candidate_y < monitor.monitor.top
            || candidate_y >= monitor.monitor.bottom
            || !is_title_bar_reachable(candidate_x, candidate_y, screen)
        {
            continue;
        }
        return Some(*monitor);
    }
    None
}

/// 启动时窗口位置：保存的位置有效且可达时优先，否则回到默认位置。
pub fn resolve_startup_position(
    saved_left: Option<f64>,
    saved_top: Option<f64>,
    effective_dpi: i32,
    screen: VirtualScreen,
) -> (i32, i32) {
    if let (Some(left), Some(top)) = (saved_left, saved_top) {
        if left.is_finite() && top.is_finite() {
            let x = scale_to_physical(left, effective_dpi);
            let y = scale_to_physical(top, effective_dpi);
            if is_title_bar_reachable(x, y, screen) {
                return (x, y);
            }
        }
    }
    (DEFAULT_WINDOW_X, DEFAULT_WINDOW_Y)
}

fn resolve_logical_size(
    saved: SavedPlacement,
    override_width: Option<i32>,
    override_height: Option<i32>,
) -> (i32, i32) {
    (
        override_width.unwrap_or_else(|| {
            resolve_logical_dimension(
                Some(saved.width),
                DEFAULT_LOGICAL_WIDTH,
                MINIMUM_LOGICAL_WIDTH,
            )
        }),
        override_height.unwrap_or_else(|| {
            resolve_logical_dimension(
                Some(saved.height),
                DEFAULT_LOGICAL_HEIGHT,
                MINIMUM_LOGICAL_HEIGHT,
            )
        }),
    )
}

/// 完整的启动摆放：显式尺寸优先于恢复值，再优先于默认值。
pub fn resolve_startup_placement(
    saved: SavedPlacement,
    override_width: Option<i32>,
    override_height: Option<i32>,
    effective_dpi: i32,
    work_width: i32,
    work_height: i32,
    screen: VirtualScreen,
) -> PhysicalPlacement {
    let (logical_width, logical_height) =
        resolve_logical_size(saved, override_width, override_height);
    let size = initial_window(
        logical_width,
        logical_height,
        effective_dpi,
        work_width,
        work_height,
    );
    let (x, y) = resolve_startup_position(saved.left, saved.top, effective_dpi, screen);
    let is_maximized = override_width.is_none() && override_height.is_none() && saved.is_maximized;
    PhysicalPlacement {
        x,
        y,
        width: size.width,
        height: size.height,
        is_maximized,
    }
}

/// 将整个矩形夹进工作区；窗口大于工作区时先收缩到工作区大小。
pub fn fit_rect(rect: WindowFrameRect, work: WindowFrameRect) -> WindowFrameRect {
    let width = rect.width().min(work.width());
    let height = rect.height().min(work.height());
    let left = rect.left.max(work.left).min(work.right - width);
    let top = rect.top.max(work.top).min(work.bottom - height);
    WindowFrameRect::new(left, top, left + width, top + height)
}

/// 多显示器下按窗口所在显示器的工作区恢复摆放，避免恢复的窗口越过任务栏。
pub fn resolve_startup_placement_in_work_area(
    saved: SavedPlacement,
    override_width: Option<i32>,
    override_height: Option<i32>,
    effective_dpi: i32,
    work: WindowFrameRect,
    screen: VirtualScreen,
) -> PhysicalPlacement {
    if work.right <= work.left || work.bottom <= work.top {
        return resolve_startup_placement(
            saved,
            override_width,
            override_height,
            effective_dpi,
            0,
            0,
            screen,
        );
    }
    let (logical_width, logical_height) =
        resolve_logical_size(saved, override_width, override_height);
    let requested = PhysicalSize {
        width: scale_to_physical(logical_width as f64, effective_dpi),
        height: scale_to_physical(logical_height as f64, effective_dpi),
    };
    let size = initial_window(
        logical_width,
        logical_height,
        effective_dpi,
        work.width(),
        work.height(),
    );
    let (x, y) = resolve_startup_position(saved.left, saved.top, effective_dpi, screen);
    let rect = WindowFrameRect::new(
        x,
        y,
        x.saturating_add(size.width),
        y.saturating_add(size.height),
    );
    let fit_position = requested.width >= work.width()
        || requested.height >= work.height()
        || rect.top < work.top
        || rect.bottom > work.bottom;
    let fitted = if fit_position {
        fit_rect(rect, work)
    } else {
        rect
    };
    let is_maximized = override_width.is_none() && override_height.is_none() && saved.is_maximized;
    PhysicalPlacement {
        x: fitted.left,
        y: fitted.top,
        width: fitted.width(),
        height: fitted.height(),
        is_maximized,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITORED_DPIS: [i32; 6] = [96, 120, 144, 168, 192, 240];
    const SCREEN: VirtualScreen = VirtualScreen {
        x: 0,
        y: 0,
        width: 3840,
        height: 2160,
    };

    fn saved(
        left: Option<f64>,
        top: Option<f64>,
        width: f64,
        height: f64,
        max: bool,
    ) -> SavedPlacement {
        SavedPlacement {
            left,
            top,
            width,
            height,
            is_maximized: max,
        }
    }

    #[test]
    fn effective_dpi_priorities() {
        assert_eq!(resolve_effective_dpi(None, false, 168), 168);
        assert_eq!(resolve_effective_dpi(None, false, 240), 240);
        assert_eq!(resolve_effective_dpi(Some(120), false, 168), 120);
        assert_eq!(resolve_effective_dpi(None, true, 168), 96);
        assert_eq!(resolve_effective_dpi(Some(144), true, 168), 144);
        assert_eq!(resolve_effective_dpi(None, false, 0), 96);
        assert_eq!(resolve_effective_dpi(None, false, -1), 96);
    }

    #[test]
    fn physical_scaling_preserves_logical_viewport() {
        assert_eq!(scale_to_physical(1180.0, 168), 2065);
        assert_eq!(scale_to_physical(760.0, 168), 1330);
        assert_eq!(scale_to_physical(1024.0, 168), 1792);
        assert_eq!(scale_to_physical(640.0, 168), 1120);
        for dpi in MONITORED_DPIS {
            let width = scale_to_physical(MINIMUM_LOGICAL_WIDTH as f64, dpi);
            let height = scale_to_physical(MINIMUM_LOGICAL_HEIGHT as f64, dpi);
            let scale = f64::from(dpi) / f64::from(BASELINE_DPI);
            assert!((f64::from(width) / scale) >= f64::from(MINIMUM_LOGICAL_WIDTH - 1));
            assert!((f64::from(height) / scale) >= f64::from(MINIMUM_LOGICAL_HEIGHT - 1));
        }
        for value in [640, 760, 1024, 1180, 2065] {
            assert_eq!(scale_to_physical(value as f64, 96), value);
        }
    }

    #[test]
    fn fitting_and_initial_window_are_bounded() {
        assert_eq!(fit_to_work_area(2065, 1920), 1920);
        assert_eq!(fit_to_work_area(1330, 1080), 1080);
        assert_eq!(fit_to_work_area(2065, 3840), 2065);
        assert_eq!(fit_to_work_area(2065, 2065), 2065);
        assert_eq!(fit_to_work_area(2065, 0), 2065);
        assert_eq!(fit_to_work_area(2065, -1), 2065);
        assert_eq!(
            initial_window(1180, 760, 168, 20000, 20000),
            PhysicalSize {
                width: 2065,
                height: 1330
            }
        );
        assert_eq!(
            initial_window(1180, 760, 168, 1920, 1080),
            PhysicalSize {
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(
            initial_window(
                1180,
                760,
                resolve_effective_dpi(None, true, 168),
                20000,
                20000
            ),
            PhysicalSize {
                width: 1180,
                height: 760
            }
        );
        assert_eq!(
            minimum_window(168, 20000, 20000),
            PhysicalSize {
                width: 1792,
                height: 1120
            }
        );
    }

    #[test]
    fn normal_launch_scales_every_monitored_dpi() {
        for system_dpi in MONITORED_DPIS {
            let rasterization_scale = f64::from(system_dpi) / f64::from(BASELINE_DPI);
            let dpi = resolve_effective_dpi(None, false, system_dpi);
            let initial = initial_window(1180, 760, dpi, 20000, 20000);
            let minimum = minimum_window(dpi, 20000, 20000);
            assert!(
                f64::from(initial.width) / rasterization_scale >= f64::from(MINIMUM_LOGICAL_WIDTH)
            );
            assert!(
                f64::from(initial.height) / rasterization_scale
                    >= f64::from(MINIMUM_LOGICAL_HEIGHT)
            );
            assert!(
                f64::from(minimum.width) / rasterization_scale >= f64::from(MINIMUM_LOGICAL_WIDTH)
            );
            assert!(
                f64::from(minimum.height) / rasterization_scale
                    >= f64::from(MINIMUM_LOGICAL_HEIGHT)
            );
        }
    }

    #[test]
    fn restored_window_size_precedes_default_but_clamps_to_minimum() {
        let placement = resolve_startup_placement(
            saved(Some(200.0), Some(150.0), 1400.0, 900.0, false),
            None,
            None,
            96,
            3840,
            2160,
            SCREEN,
        );
        assert_eq!(
            placement,
            PhysicalPlacement {
                x: 200,
                y: 150,
                width: 1400,
                height: 900,
                is_maximized: false
            }
        );

        let placement = resolve_startup_placement(
            saved(Some(0.0), Some(0.0), 1400.0, 900.0, false),
            Some(1024),
            Some(640),
            96,
            3840,
            2160,
            SCREEN,
        );
        assert_eq!((placement.width, placement.height), (1024, 640));

        let placement = resolve_startup_placement(
            saved(None, None, 400.0, 300.0, false),
            None,
            None,
            96,
            3840,
            2160,
            SCREEN,
        );
        assert_eq!(
            (placement.width, placement.height),
            (MINIMUM_LOGICAL_WIDTH, MINIMUM_LOGICAL_HEIGHT)
        );

        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let placement = resolve_startup_placement(
                saved(None, None, bad, bad, false),
                None,
                None,
                96,
                3840,
                2160,
                SCREEN,
            );
            assert_eq!(
                (placement.width, placement.height),
                (DEFAULT_LOGICAL_WIDTH, DEFAULT_LOGICAL_HEIGHT)
            );
        }
    }

    #[test]
    fn startup_position_and_probe_boundaries() {
        assert_eq!(
            resolve_startup_position(Some(600.0), Some(400.0), 96, SCREEN),
            (600, 400)
        );
        assert_eq!(
            resolve_startup_position(Some(9000.0), Some(5000.0), 96, SCREEN),
            (80, 80)
        );
        assert_eq!(
            resolve_startup_position(Some(-4000.0), Some(100.0), 96, SCREEN),
            (80, 80)
        );
        assert_eq!(
            resolve_startup_position(Some(600.0), Some(400.0), 96, VirtualScreen::default()),
            (600, 400)
        );
        let screen = VirtualScreen {
            x: 0,
            y: 0,
            width: 1000,
            height: 800,
        };
        assert!(is_title_bar_reachable(0, 0, screen));
        assert!(is_title_bar_reachable(-79, 0, screen));
        assert!(!is_title_bar_reachable(-81, 0, screen));
        assert!(!is_title_bar_reachable(1000 - TITLE_BAR_PROBE_X, 0, screen));
        assert!(!is_title_bar_reachable(0, 800 - TITLE_BAR_PROBE_Y, screen));
        assert_eq!(
            resolve_startup_position(
                Some(171.42857142857142),
                Some(114.28571428571429),
                168,
                SCREEN
            ),
            (300, 200)
        );
    }

    #[test]
    fn maximized_state_restores_only_without_size_overrides() {
        let placement = resolve_startup_placement(
            saved(Some(100.0), Some(100.0), 1180.0, 760.0, true),
            None,
            None,
            96,
            3840,
            2160,
            SCREEN,
        );
        assert!(placement.is_maximized);
        let placement = resolve_startup_placement(
            saved(Some(100.0), Some(100.0), 1180.0, 760.0, true),
            Some(1180),
            Some(760),
            96,
            3840,
            2160,
            SCREEN,
        );
        assert!(!placement.is_maximized);
    }

    #[test]
    fn logical_round_trip_and_dpi_change() {
        for dpi in MONITORED_DPIS {
            for logical in [640, 760, 1024, 1180, 1400] {
                let round_trip = to_logical(scale_to_physical(logical as f64, dpi), dpi);
                assert!((round_trip - logical as f64).abs() < 1.0);
            }
            for (x, y) in [(0, 0), (80, 80), (300, 200), (1920, 1080), (-79, 40)] {
                let lx = to_logical(x, dpi);
                let ly = to_logical(y, dpi);
                assert_eq!(
                    resolve_startup_position(Some(lx), Some(ly), dpi, SCREEN),
                    (x, y)
                );
            }
        }
        assert_eq!(
            scale_for_dpi_change(1180, 760, 96, 120),
            PhysicalSize {
                width: 1475,
                height: 950
            }
        );
        assert_eq!(
            scale_for_dpi_change(1280, 800, 120, 96),
            PhysicalSize {
                width: 1024,
                height: 640
            }
        );
        assert_eq!(
            scale_for_dpi_change(1024, 640, 96, 168),
            PhysicalSize {
                width: 1792,
                height: 1120
            }
        );
        assert_eq!(
            scale_for_dpi_change(1180, 760, 0, 120),
            PhysicalSize {
                width: 1180,
                height: 760
            }
        );
        assert_eq!(
            scale_for_dpi_change(1180, 760, 96, 0),
            PhysicalSize {
                width: 1180,
                height: 760
            }
        );
        assert_eq!(
            scale_for_dpi_change(0, 0, 96, 120),
            PhysicalSize {
                width: 0,
                height: 0
            }
        );
    }

    #[test]
    fn restore_clamps_to_target_monitor_work_area() {
        let work = WindowFrameRect::new(2560, 0, 4480, 1040);
        let screen = VirtualScreen {
            x: 0,
            y: 0,
            width: 4480,
            height: 1440,
        };
        let placement = resolve_startup_placement_in_work_area(
            saved(Some(2600.0), Some(100.0), 2500.0, 1300.0, false),
            None,
            None,
            96,
            work,
            screen,
        );
        assert_eq!(
            placement,
            PhysicalPlacement {
                x: 2560,
                y: 0,
                width: 1920,
                height: 1040,
                is_maximized: false
            }
        );

        let placement = resolve_startup_placement_in_work_area(
            saved(Some(2660.0), Some(120.0), 1180.0, 760.0, false),
            None,
            None,
            96,
            work,
            screen,
        );
        assert_eq!(
            placement,
            PhysicalPlacement {
                x: 2660,
                y: 120,
                width: 1180,
                height: 760,
                is_maximized: false
            }
        );

        let placement = resolve_startup_placement_in_work_area(
            saved(Some(4000.0), Some(100.0), 1180.0, 760.0, false),
            None,
            None,
            96,
            work,
            screen,
        );
        assert_eq!(
            placement,
            PhysicalPlacement {
                x: 4000,
                y: 100,
                width: 1180,
                height: 760,
                is_maximized: false
            }
        );

        let work = WindowFrameRect::new(0, 0, 2560, 1360);
        let screen = VirtualScreen {
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
        };
        let placement = resolve_startup_placement_in_work_area(
            saved(Some(80.0), Some(80.0), 1024.0, 640.0, false),
            None,
            None,
            192,
            work,
            screen,
        );
        assert_eq!(
            placement,
            PhysicalPlacement {
                x: 160,
                y: 80,
                width: 2048,
                height: 1280,
                is_maximized: false
            }
        );

        let placement = resolve_startup_placement_in_work_area(
            saved(Some(9000.0), Some(5000.0), 1180.0, 760.0, false),
            None,
            None,
            96,
            WindowFrameRect::default(),
            VirtualScreen {
                x: 0,
                y: 0,
                width: 4480,
                height: 1440,
            },
        );
        assert_eq!(
            placement,
            PhysicalPlacement {
                x: 80,
                y: 80,
                width: 1180,
                height: 760,
                is_maximized: false
            }
        );

        let secondary_work = WindowFrameRect::new(2560, 0, 4480, 1040);
        let placement = resolve_startup_placement_in_work_area(
            saved(Some(2600.0), Some(100.0), 2500.0, 1300.0, true),
            None,
            None,
            96,
            secondary_work,
            VirtualScreen {
                x: 0,
                y: 0,
                width: 4480,
                height: 1440,
            },
        );
        assert!(placement.is_maximized);
    }

    #[test]
    fn monitor_selection_uses_each_monitors_dpi() {
        let monitors = [
            MonitorCandidate {
                monitor: WindowFrameRect::new(0, 0, 2560, 1440),
                work: WindowFrameRect::new(0, 0, 2560, 1370),
                dpi: 168,
            },
            MonitorCandidate {
                monitor: WindowFrameRect::new(2560, 0, 4480, 1080),
                work: WindowFrameRect::new(2560, 0, 4480, 1040),
                dpi: 96,
            },
        ];
        let screen = VirtualScreen {
            x: 0,
            y: 0,
            width: 4480,
            height: 1440,
        };
        let selected =
            try_select_startup_monitor(Some(2660.0), Some(120.0), &monitors, screen).expect("副屏");
        assert_eq!(selected.dpi, 96);
        assert_eq!(selected.work.left, 2560);
        let selected =
            try_select_startup_monitor(Some(300.0), Some(200.0), &monitors, screen).expect("主屏");
        assert_eq!(selected.dpi, 168);

        let monitors = [
            MonitorCandidate {
                monitor: WindowFrameRect::new(0, 0, 2560, 1440),
                work: WindowFrameRect::new(0, 0, 2560, 1400),
                dpi: 168,
            },
            MonitorCandidate {
                monitor: WindowFrameRect::new(-1920, 0, 0, 1080),
                work: WindowFrameRect::new(-1920, 0, 0, 1040),
                dpi: 96,
            },
        ];
        let screen = VirtualScreen {
            x: -1920,
            y: 0,
            width: 4480,
            height: 1440,
        };
        let selected = try_select_startup_monitor(Some(-1800.0), Some(120.0), &monitors, screen)
            .expect("负坐标副屏");
        assert_eq!(selected.dpi, 96);
        assert_eq!(selected.monitor.left, -1920);

        let single = [MonitorCandidate {
            monitor: WindowFrameRect::new(0, 0, 2560, 1440),
            work: WindowFrameRect::new(0, 0, 2560, 1400),
            dpi: 96,
        }];
        let screen = VirtualScreen {
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
        };
        assert!(try_select_startup_monitor(Some(9000.0), Some(5000.0), &single, screen).is_none());
        assert!(try_select_startup_monitor(Some(f64::NAN), Some(120.0), &single, screen).is_none());
    }
}
