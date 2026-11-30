using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text.Json;
using Augit.Infrastructure.Settings;
using Microsoft.Web.WebView2.Core;

namespace Augit.Shell;

/// <summary>
/// 原生 Win32 外壳窗口：只负责窗口框架、尺寸与 WebView2 控件的承载，界面内容全部由网页层渲染。
/// </summary>
internal sealed partial class ShellWindow : IDisposable
{
    private const string WindowClassName = "Augit.Shell.Window";
    private const string DefaultVirtualHost = "augit.local";
    // 视觉稿自绘标题栏（含窗口按钮），所以窗口本身不带 caption：
    // WS_OVERLAPPEDWINDOW 去掉 WS_CAPTION 后仍是可缩放的重叠窗口（最大化按工作区、任务栏图标保留），
    // 客户区顶到窗口边由 WM_NCCALCSIZE 处理，拖动/缩放由 WM_NCHITTEST 处理。
    private const int WsCaption = 0x00C00000;
    private const int WsFramelessWindow = 0x00CF0000 & ~WsCaption;
    // 应用主图标由 csc /win32icon 写入资源 ID 32512（IDI_APPLICATION）；窗口类与 WM_SETICON 都取它。
    private const int AppIconResource = 32512;
    private const uint ImageIcon = 1;
    private const uint LrShared = 0x00008000;
    private const uint WmSetIcon = 0x0080;
    private const int IconSmall = 0;
    private const int IconBig = 1;

    private const uint WmNcCalcSize = 0x0083;
    private const uint WmNcHitTest = 0x0084;
    private const uint WmNclButtonDown = 0x00A1;
    // 系统设置变化广播。lParam 指向变化区域名，应用模式（浅色/深色）用 "ImmersiveColorSet"。
    private const uint WmSettingChange = 0x001A;
    // 网页层发起的标题栏拖动：先回响应，再进入系统移动循环（见 HandleWindowCommand）。
    private const uint StartDragMessage = 0x0400 + 5;
    private const uint StartResizeMessage = 0x0400 + 6;
    private const int HtCaption = 2;
    private const int SwShow = 5;
    private const int SwShowMaximized = 3;
    private const int SwMinimize = 6;
    private const int SwRestore = 9;
    private const int MonitorDefaultToNearest = 2;
    // 双击判定用的系统度量：双击时间与双击矩形的宽高。
    private const int SystemMetricsCxDoubleClick = 36;
    private const int SystemMetricsCyDoubleClick = 37;
    // SetWindowPos 的重算框架标志：让系统在窗口登记之后再发一次 WM_NCCALCSIZE。
    private const int SwpNosize = 0x0001;
    private const int SwpNomove = 0x0002;
    private const int SwpNozorder = 0x0004;
    private const int SwpNoactivate = 0x0010;
    private const int SwpFramechanged = 0x0020;
    private const int SystemMetricsXVirtualScreen = 76;
    private const int SystemMetricsYVirtualScreen = 77;
    private const int SystemMetricsCxVirtualScreen = 78;
    private const int SystemMetricsCyVirtualScreen = 79;
    private const uint WmSize = 0x0005;
    private const uint WmClose = 0x0010;
    private const uint WmDestroy = 0x0002;
    private const uint WmDpichanged = 0x02E0;
    private const uint WmEntersizemove = 0x0231;
    private const uint WmExitsizemove = 0x0232;
    private const uint WmGetMinMaxInfo = 0x0024;

    private const int IdiApplication = 32512;
    private const uint SpiGetWorkArea = 0x0030;
    private const int ErrorClassAlreadyExists = 1410;
    private const uint InitializeMessage = 0x0400 + 1;
    private const uint ReplyMessage = 0x0400 + 3;

    private static readonly Dictionary<nint, ShellWindow> LiveWindows = [];
    private static readonly Lock LoaderGate = new();
    private static nint _loaderModule;
    private static readonly WindowProcedure Procedure = OnWindowMessage;
    private static bool _classRegistered;
    private static bool _messageLoopRunning;

    private readonly ShellOptions _options;
    private readonly WindowPlacementSettings _savedPlacement;
    private readonly bool _persistPlacement;
    // 本窗口读写的设置文件；审计可显式指定，普通启动仍是用户默认设置。
    private readonly SettingsStore _settingsStore;
    private readonly nint _instance;
    private nint _window;
    private int _effectiveDpi;
    private bool _inSizeMove;
    private int _sizeMoveDpi;
    private PhysicalSize _sizeMoveClient;
    private PhysicalSize? _pendingDpiSize;
    private bool _startupMaximized;
    // 上一次推给网页层的最大化状态；只在真的变化时推送，避免每次 WM_SIZE 都跨进程发消息。
    private bool? _reportedMaximized;
    // 最近一次下发给网页层的生效主题；系统应用模式变化时用它判断是否需要推送。
    private string? _notifiedTheme;
    // 标题栏双击判定：上一次标题栏按下的时刻与位置。
    private long _lastDragTick;
    private ShellPoint _lastDragPoint;
    // 待执行的边缘缩放命中码（网页层报告 -> 消息队列 -> 系统缩放循环）。
    private int _pendingResizeCode;
    private Rect _workArea;
    private bool _hasWorkArea;
    private readonly ShellBridge _bridge;
    private CoreWebView2Environment? _environment;
    private CoreWebView2Controller? _controller;
    private ShellModalHost? _modalHost;
    private const uint ModalDragMessage = 0x0400 + 7;
    private bool _disposed;
    private readonly Queue<string> _pendingReplies = new();

    public ShellWindow(ShellOptions options, WindowPlacementSettings? savedPlacement = null, ShellWindow? settingsOwner = null)
    {
        _settingsOwner = settingsOwner;
        TraceStartupStage("window-create-start");
        TraceSettingsStage("created");
        _options = options;
        _savedPlacement = savedPlacement ?? new();
        _settingsStore = new SettingsStore(options.SettingsFile);
        // 审计与视觉对照会显式指定场景、DPI 或尺寸；这些运行不得把审计窗口写进用户设置。
        _persistPlacement = settingsOwner is null && options is
        { Width: null, Height: null, Dpi: null, PixelExact: false, NoSessionRestore: false, Scene: null or "" };
        _bridge = settingsOwner?._bridge ?? new ShellBridge(options.WorkspaceRoot, Notify, _settingsStore, updatesEnabled: !options.HasIsolatedState && options.Scene is null);
        // 窗口命令（自绘窗口按钮、标题栏拖动）只有窗口能做：桥接层不认识 HWND。
        if (settingsOwner is null) _bridge.WindowCommandHandler = HandleWindowCommand;
        _instance = GetModuleHandle(null);
        // 设置窗必须跟随 Owner 当前显示器的 DPI；跟随系统 DPI 会在主屏 175%
        // 而进程启动于 150% 时把 1040x672 逻辑尺寸缩小成 891x576 CSS。
        int startupDpi = settingsOwner is not null && GetDpiForWindow(settingsOwner._window) is > 0 and var ownerDpi
            ? (int)ownerDpi
            : (int)GetDpiForSystem();
        _effectiveDpi = ShellWindowSizing.ResolveEffectiveDpi(
            options.Dpi,
            options.PixelExact,
            startupDpi);
        RegisterWindowClass();
        _window = CreateWindowInstance();
        if (_window == 0)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "创建外壳窗口失败。");
        }

        LiveWindows[_window] = this;
        TraceStartupStage("window-created");

        // 关键：CreateWindowEx 内部会先发一次 WM_NCCALCSIZE，那时窗口还没登记，
        // 只能由默认过程按 caption + 边框算出非客户区，原生标题栏与按钮就是这么出现的
        // （实测 GWL_STYLE 带回 WS_CAPTION、客户区上边距 52 物理像素）。
        // SWP_FRAMECHANGED 会让系统在窗口已经登记之后再算一次框架，这次才落到我们的规则上。
        _ = SetWindowPos(
            _window,
            0,
            0,
            0,
            0,
            0,
            SwpFramechanged | SwpNomove | SwpNosize | SwpNozorder | SwpNoactivate);
        // WebView2 的控件创建必须在消息循环开始之后进行：CreateCoreWebView2ControllerAsync
        // 依赖 Shell 嵌入式浏览器在 UI 线程上泵消息，若在 Main 里等待会直接死锁。
        if (!PostMessage(_window, InitializeMessage, 0, 0))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "投递界面初始化消息失败。");
        }
    }

    /// <summary>原生窗口句柄；供单实例登记与外部诊断使用。</summary>
    public nint Handle => _window;

    public void Show()
    {
        // 上次退出时是最大化，就按最大化显示；尺寸来自设置的还原矩形。
        ShowWindow(_window, _startupMaximized ? SwShowMaximized : SwShow);
    }

    public static int RunMessageLoop()
    {
        _messageLoopRunning = true;
        while (GetMessage(out NativeMessage message, 0, 0, 0) > 0)
        {
            TranslateMessage(ref message);
            DispatchMessage(ref message);
        }

        _messageLoopRunning = false;
        return 0;
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        TraceSettingsStage("dispose-start");
        _settingsStartupTimeout?.Dispose();
        _settingsPrewarmTimer?.Dispose();
        _settingsPrewarmTimer = null;
        _settingsChild?.Dispose();
        _settingsChild = null;
        _modalHost?.Dispose();
        _modalHost = null;
        // 独立设置须先从桌面撤下，再释放控制器，避免异常清理露出空客户区。
        ReleaseSettingsOwner();
        TraceSettingsStage("owner-released");
        _controller?.Close();
        TraceSettingsStage("controller-closed");
        _controller = null;
        if (_window != 0)
        {
            LiveWindows.Remove(_window);
            DestroyWindow(_window);
            _window = 0;
        }
        TraceSettingsStage("disposed");
        ExportSettingsStages();
    }

    private static void RegisterWindowClass()
    {
        if (_classRegistered)
        {
            return;
        }

        WindowClass windowClass = new()
        {
            Size = (uint)Marshal.SizeOf<WindowClass>(),
            Style = 0x0002 | 0x0001,
            WindowProcedure = Marshal.GetFunctionPointerForDelegate(Procedure),
            Instance = GetModuleHandle(null),
            Cursor = LoadCursor(0, IdiApplication),
            Icon = LoadApplicationIcon(32),
            SmallIcon = LoadApplicationIcon(16),
            ClassName = WindowClassName,
        };
        ushort atom = RegisterClassEx(ref windowClass);
        int error = Marshal.GetLastWin32Error();
        if (atom == 0 && error != ErrorClassAlreadyExists)
        {
            throw new Win32Exception(error, "注册外壳窗口类失败。");
        }

        _classRegistered = true;
    }

    /// <summary>
    /// 从可执行文件的主图标资源加载窗口图标。
    /// 先按精确尺寸取，资源里缺少该尺寸时退回 LoadIcon 的默认尺寸。
    /// </summary>
    private static nint LoadApplicationIcon(int size)
    {
        nint module = GetModuleHandle(null);
        nint icon = LoadImage(module, AppIconResource, ImageIcon, size, size, LrShared);
        if (icon != 0)
        {
            return icon;
        }

        icon = LoadIcon(module, AppIconResource);
        return icon != 0 ? icon : LoadIcon(0, AppIconResource);
    }

    /// <summary>
    /// 清理历史会话目录。只删除本应用创建的 Session-* 目录；
    /// 仍被其它实例占用的目录删不掉，忽略即可，不影响本次启动。
    /// </summary>
    private static void CleanStaleSessions(string root, string keep)
    {
        if (!Directory.Exists(root))
        {
            return;
        }

        foreach (string directory in Directory.EnumerateDirectories(root, "Session-*"))
        {
            if (string.Equals(directory, keep, StringComparison.OrdinalIgnoreCase))
            {
                continue;
            }

            try
            {
                Directory.Delete(directory, true);
            }
            catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
            {
                // 目录正被其它实例使用；下次启动再试。
            }
        }
    }

    private nint CreateWindowInstance()
    {
        // 窗口按生效 DPI 放大，使界面拿到与视觉稿一致的逻辑视口；再收敛到窗口所在
        // 显示器的工作区。多屏分辨率不同时不能只按主屏工作区收敛，否则在大主屏保存的
        // 窗口移到小副屏重启后会大部分落在屏外。
        _hasWorkArea = SystemParametersInfo(SpiGetWorkArea, 0, ref _workArea, 0);
        SavedPlacement saved = new(
            _savedPlacement.Left,
            _savedPlacement.Top,
            _savedPlacement.Width,
            _savedPlacement.Height,
            _savedPlacement.IsMaximized);
        VirtualScreen virtualScreen = new(
            GetSystemMetrics(SystemMetricsXVirtualScreen),
            GetSystemMetrics(SystemMetricsYVirtualScreen),
            GetSystemMetrics(SystemMetricsCxVirtualScreen),
            GetSystemMetrics(SystemMetricsCyVirtualScreen));
        PhysicalPlacement placement;
        if (_options.Width is null && _options.Height is null)
        {
            // 保存的位置是逻辑单位，但不同显示器的 DPI 不同。逐个显示器尝试用
            // 它自己的 DPI 解释保存坐标；不能只按系统 DPI 缩放，否则 175% 主屏 +
            // 100% 副屏时，副屏上的 2660 会被放大到虚拟屏外并回退到主屏默认位置。
            WindowFrameRect targetWork = new(0, 0, WorkWidth, WorkHeight);
            if (_options.Dpi is null && !_options.PixelExact
                && TryResolveStartupMonitor(saved.Left, saved.Top, virtualScreen, out WindowFrameRect monitorWork, out int monitorDpi))
            {
                targetWork = monitorWork;
                _effectiveDpi = monitorDpi;
            }
            else
            {
                (int targetX, int targetY) = ShellWindowSizing.ResolveStartupPosition(
                    saved.Left,
                    saved.Top,
                    _effectiveDpi,
                    virtualScreen);
                if (TryGetMonitorWorkAreaAtPoint(targetX + 1, targetY + 1, out WindowFrameRect fallbackWork))
                {
                    targetWork = fallbackWork;
                }
            }

            placement = ShellWindowSizing.ResolveStartupPlacementInWorkArea(
                saved,
                null,
                null,
                _effectiveDpi,
                targetWork,
                virtualScreen);
        }
        else
        {
            // 审计用显式 --width/--height 必须保持确定尺寸，继续沿用主屏工作区路径。
            placement = ShellWindowSizing.ResolveStartupPlacement(
                saved,
                _options.Width,
                _options.Height,
                _effectiveDpi,
                WorkWidth,
                WorkHeight,
                virtualScreen);
        }

        _startupMaximized = placement.IsMaximized;

        nint window = CreateWindowEx(
            0,
            WindowClassName,
            ShellWindowTitle.Resolve(_options, _settingsOwner is not null),
            _settingsOwner is null ? WsFramelessWindow : 0x00C80000,
            placement.X,
            placement.Y,
            placement.Width,
            placement.Height,
            _settingsOwner?._window ?? 0,
            0,
            _instance,
            0);
        if (window != 0)
        {
            // 无 caption 窗口的 taskbar/Alt-Tab 图标由窗口图标提供；同时设置大小两种尺寸。
            _ = SendMessage(window, WmSetIcon, IconBig, LoadApplicationIcon(32));
            _ = SendMessage(window, WmSetIcon, IconSmall, LoadApplicationIcon(16));
        }

        return window;
    }

    /// <summary>
    /// 命中测试（规格：视觉稿自绘标题栏与边框）。
    ///
    /// 判定规则全部在 <see cref="ShellWindowFrame"/> 里并有单元测试：边缘给缩放码，
    /// 其余一律 HtClient——标题栏左侧是主菜单、工作区与分支等真实控件，返回 HTCAPTION
    /// 会让系统在按下瞬间进入移动循环，这些控件永远收不到点击。拖动由网页层发起
    /// （网页知道按在哪个元素上），窗口再用 WM_NCLBUTTONDOWN/HTCAPTION 交给系统，
    /// 因此贴边、双击最大化、从最大化拖出还原都保持原生行为。
    /// </summary>
    private nint HitTest(nint lParam)
    {
        int x = unchecked((short)(long)lParam);
        int y = unchecked((short)((long)lParam >> 16));
        if (!GetWindowRect(_window, out Rect rect))
        {
            return ShellWindowFrame.HtClient;
        }

        return ShellWindowFrame.HitTest(
            x,
            y,
            new WindowFrameRect(rect.Left, rect.Top, rect.Right, rect.Bottom),
            _effectiveDpi,
            IsMaximized());
    }

    /// <summary>
    /// 没有非客户区：客户区铺满整个窗口（标题栏与边框都由视觉稿自绘）。
    /// 最大化时把客户区钉回显示器工作区，否则系统给最大化窗口外扩的一圈边框
    /// 会把界面推到屏幕外，标题栏右侧的窗口按钮被裁掉。
    /// </summary>
    private nint AdjustMaximizedClient(nint lParam, nint wParam)
    {
        // 只有 NCCALCSIZE_PARAMS 形式（wParam 为真）才带三个矩形可供改写。
        if (wParam == 0 || lParam == 0 || !IsMaximized() || !TryGetMonitorWorkArea(out WindowFrameRect work))
        {
            return 0;
        }

        NcCalcSizeParams parameters = Marshal.PtrToStructure<NcCalcSizeParams>(lParam);
        WindowFrameRect monitor = new(
            parameters.Window.Left,
            parameters.Window.Top,
            parameters.Window.Right,
            parameters.Window.Bottom);
        WindowFrameRect client = ShellWindowFrame.MaximizedClientRect(monitor, work);
        parameters.Window = new Rect
        {
            Left = client.Left,
            Top = client.Top,
            Right = client.Right,
            Bottom = client.Bottom,
        };
        Marshal.StructureToPtr(parameters, lParam, fDeleteOld: false);
        return 0;
    }

    private bool TryGetMonitorWorkArea(out WindowFrameRect work)
    {
        work = default;
        nint monitor = MonitorFromWindow(_window, MonitorDefaultToNearest);
        if (monitor == 0)
        {
            return false;
        }

        MonitorInfo info = new() { Size = Marshal.SizeOf<MonitorInfo>() };
        if (!GetMonitorInfo(monitor, ref info))
        {
            return false;
        }

        work = new WindowFrameRect(info.Work.Left, info.Work.Top, info.Work.Right, info.Work.Bottom);
        return true;
    }

    /// <summary>
    /// 取指定屏幕坐标最近显示器的工作区和有效 DPI。启动时窗口尚未创建，
    /// 不能用 MonitorFromWindow；先按保存位置解析目标点，再决定尺寸收敛到哪块屏。
    /// </summary>
    private static bool TryGetMonitorAtPoint(int x, int y, out WindowFrameRect work, out int dpi)
    {
        work = default;
        dpi = 0;
        nint monitor = MonitorFromPoint(new ShellPoint { X = x, Y = y }, MonitorDefaultToNearest);
        if (monitor == 0)
        {
            return false;
        }

        MonitorInfo info = new() { Size = Marshal.SizeOf<MonitorInfo>() };
        if (!GetMonitorInfo(monitor, ref info))
        {
            return false;
        }

        work = new WindowFrameRect(info.Work.Left, info.Work.Top, info.Work.Right, info.Work.Bottom);
        if (GetDpiForMonitor(monitor, 0, out uint dpiX, out _) >= 0 && dpiX > 0)
        {
            dpi = (int)dpiX;
        }

        return true;
    }

    private static bool TryGetMonitorWorkAreaAtPoint(int x, int y, out WindowFrameRect work)
        => TryGetMonitorAtPoint(x, y, out work, out _);

    /// <summary>
    /// 用每个显示器自己的 DPI 解释保存的逻辑坐标，找到保存位置真正所属的显示器。
    /// 例：主屏 175% + 副屏 100%，保存的副屏 left=2660 按 175% 会落到虚拟屏外，
    /// 按副屏 100% 才落在副屏内。
    /// </summary>
    private static bool TryResolveStartupMonitor(
        double? savedLeft,
        double? savedTop,
        VirtualScreen screen,
        out WindowFrameRect work,
        out int dpi)
    {
        work = default;
        dpi = 0;
        List<MonitorCandidate> candidates = [];
        MonitorEnumProc callback = (nint monitor, nint hdc, nint rect, nint data) =>
        {
            MonitorInfo info = new() { Size = Marshal.SizeOf<MonitorInfo>() };
            if (!GetMonitorInfo(monitor, ref info)
                || GetDpiForMonitor(monitor, 0, out uint dpiX, out _) < 0
                || dpiX == 0)
            {
                return true;
            }

            candidates.Add(new MonitorCandidate(
                new WindowFrameRect(info.Monitor.Left, info.Monitor.Top, info.Monitor.Right, info.Monitor.Bottom),
                new WindowFrameRect(info.Work.Left, info.Work.Top, info.Work.Right, info.Work.Bottom),
                (int)dpiX));
            return true;
        };

        _ = EnumDisplayMonitors(0, 0, callback, 0);
        if (!ShellWindowSizing.TrySelectStartupMonitor(savedLeft, savedTop, candidates, screen, out MonitorCandidate selected))
        {
            return false;
        }

        work = selected.Work;
        dpi = selected.Dpi;
        return true;
    }

    private bool IsMaximized() => _window != 0 && IsZoomed(_window);

    /// <summary>
    /// 窗口命令：视觉稿自绘的最小化/最大化/关闭按钮与标题栏拖动。
    ///
    /// 由窗口自己实现而不是放进 ShellBridge：桥接层只有工作区与 Git 能力，不认识 HWND。
    /// 无 caption 之后这三个按钮是用户唯一能关闭/最小化窗口的入口，必须真的可用。
    /// </summary>
    private object? HandleWindowCommand(string method, JsonElement parameters)
    {
        switch (method)
        {
            case "window/query":
                return WindowState();

            case "window/content-ready":
                // 首次内容完成一次浏览器绘制机会后再预热，重复通知不推迟计时。
                if (!_mainContentReady)
                {
                    _mainContentReady = true;
                    TraceStartupStage("content-ready");
                    _ = StartupStageTrace.Current.ExportAsync();
                    ScheduleSettingsPrewarm();
                }
                return WindowState();

            case "window/drag":
                // 不能就地进入移动循环：SendMessage(WM_NCLBUTTONDOWN) 会一直阻塞到松手，
                // 网页层那次 invoke 只能等拖动结束才拿到响应（长拖动直接超时）。
                // 投递到消息队列即可，鼠标此刻仍然按着，移动循环照样从按下点开始。
                StartWindowDragOrToggleMaximize();
                return WindowState();
            case "window/minimize":
                _ = ShowWindow(_window, SwMinimize);
                return WindowState();

            // 网页层报告的边缘缩放：与拖动同路，用 WM_NCLBUTTONDOWN + HT 码交给系统。
            case "window/resize":
                StartWindowResize(parameters);
                return WindowState();

            case "window/maximize":
                bool maximize = !IsMaximized();
                _ = ShowWindow(_window, maximize ? SwShowMaximized : SwRestore);
                // 立即回报目标状态：状态栏与标题栏图标要马上跟着变，
                // 而 WM_SIZE 的实际状态由 NotifyWindowState 在系统调整完成后兜底纠正。
                return new { maximized = maximize, minimized = false };

            case "window/close":
                _ = PostMessage(_window, WmClose, 0, 0);
                return WindowState();

            default:
                throw new BridgeValidationException($"未知的窗口方法：{method}");
        }
    }

    /// <summary>当前窗口状态；网页层用它初始化最大化的图标与悬停说明。</summary>
    private object WindowState() => new { maximized = IsMaximized(), minimized = IsIconic(_window) };

    /// <summary>
    /// 标题栏空白处按下：双击切换最大化，否则开始系统移动循环。
    ///
    /// 窗口没有 caption，输入层不会为标题栏产生 WM_NCLBUTTONDBLCLK，系统的移动循环也拿不到
    /// 双击消息（实测：真实双击标题栏空白处，窗口不会最大化），所以双击必须自己判定。
    /// </summary>
    private void StartWindowDragOrToggleMaximize()
    {
        if (_window == 0)
        {
            return;
        }

        // 与原生 caption 一样带上按下点：移动循环用它计算光标在窗口内的偏移。
        int anchor = 0;
        ShellPoint cursor = default;
        if (GetCursorPos(out cursor))
        {
            anchor = (cursor.Y << 16) | (cursor.X & 0xFFFF);
        }

        long now = Environment.TickCount64;
        bool doubleClick = ShellWindowFrame.IsCaptionDoubleClick(
            _lastDragTick,
            _lastDragPoint.X,
            _lastDragPoint.Y,
            now,
            cursor.X,
            cursor.Y,
            (int)GetDoubleClickTime(),
            GetSystemMetrics(SystemMetricsCxDoubleClick) / 2,
            GetSystemMetrics(SystemMetricsCyDoubleClick) / 2);
        if (doubleClick)
        {
            // 与原生 caption 一致：在第二次按下时就切换最大化/还原，第三次按下重新算单击。
            _lastDragTick = 0;
            _lastDragPoint = default;
            _ = ShowWindow(_window, IsMaximized() ? SwRestore : SwShowMaximized);
            NotifyWindowState();
            return;
        }

        _lastDragTick = now;
        _lastDragPoint = cursor;
        if (!PostMessage(_window, StartDragMessage, 0, 0))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "发起窗口拖动失败。");
        }
    }

    /// <summary>系统移动循环入口（消息队列回调，见 StartWindowDragOrToggleMaximize）。</summary>
    private void BeginPendingDrag()
    {
        if (_window == 0)
        {
            return;
        }

        int anchor = 0;
        if (GetCursorPos(out ShellPoint cursor))
        {
            anchor = (cursor.Y << 16) | (cursor.X & 0xFFFF);
        }

        _ = ReleaseCapture();
        _ = SendMessage(_window, WmNclButtonDown, HtCaption, anchor);
    }

    /// <summary>
    /// 网页层报告的边缘按下：记录边后投递，由系统按原生缩放循环处理。
    ///
    /// 同样不能就地 SendMessage：缩放循环会阻塞到松手，网页层那次 invoke 得等到拖动结束。
    /// </summary>
    private void StartWindowResize(JsonElement parameters)
    {
        if (_window == 0 || IsMaximized())
        {
            // 最大化时不提供边缘缩放（与命中测试同一规则）。
            return;
        }

        string? edge = parameters.ValueKind == JsonValueKind.Object
            && parameters.TryGetProperty("edge", out JsonElement element)
            && element.ValueKind == JsonValueKind.String
                ? element.GetString()
                : null;
        int code = ShellWindowFrame.ResizeCode(edge);
        if (code == 0)
        {
            return;
        }

        _pendingResizeCode = code;
        if (!PostMessage(_window, StartResizeMessage, 0, 0))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "发起窗口缩放失败。");
        }
    }

    /// <summary>系统缩放循环入口（消息队列回调，见 StartWindowResize）。</summary>
    private void BeginPendingResize()
    {
        int code = _pendingResizeCode;
        _pendingResizeCode = 0;
        if (_window == 0 || code == 0)
        {
            return;
        }

        int anchor = 0;
        if (GetCursorPos(out ShellPoint cursor))
        {
            anchor = (cursor.Y << 16) | (cursor.X & 0xFFFF);
        }

        _ = ReleaseCapture();
        _ = SendMessage(_window, WmNclButtonDown, code, anchor);
    }

    /// <summary>窗口状态变化时通知网页层（用户用快捷键、双击、贴边或拖拽改变状态时也要同步）。</summary>
    private void NotifyWindowState()
    {
        bool maximized = IsMaximized();
        if (_reportedMaximized == maximized)
        {
            return;
        }

        _reportedMaximized = maximized;
        Notify("window/state", new { maximized, minimized = IsIconic(_window) });
    }

    /// <summary>
    /// 系统设置变化后，如果变化的是「应用模式」且主题设置为跟随系统，就重新解析主题并下发。
    /// </summary>
    /// <remarks>
    /// Windows 在切换浅色/深色应用模式时广播 <c>WM_SETTINGCHANGE</c>，区域名放在 <c>lParam</c>
    /// 指向的宽字符串里。同一条消息也用于其它设置变化（语言、无障碍等），因此必须按区域名过滤。
    /// 主题只替换颜色，不改变尺寸与布局，所以这里只推送主题、不做重新布局。
    /// </remarks>
    private void OnSystemSettingChange(nint lParam)
    {
        if (lParam == 0)
        {
            return;
        }

        string? area = Marshal.PtrToStringUni(lParam);
        if (!ShellTheme.IsImmersiveColorSet(area))
        {
            return;
        }

        // 已下发过就以已下发的为准，避免窗口过程被重入时拿不到最新值。
        // Theme 在 Program 里一定已被解析成具体主题，这里的兜底只为满足可空性检查。
        string current = _notifiedTheme ?? _options.Theme ?? "Light";
        string? next = ShellTheme.NextOnSystemChange(_settingsThemeMode ?? _options.ThemeMode, ShellSystemTheme.DetectDark(), current);
        if (next is null)
        {
            return;
        }

        _notifiedTheme = next;
        // 外壳自己的底色也要跟着换：WebView2 的默认背景在页面重绘前仍然可见（深色下是白闪）。
        ApplySurfaceColor(next);
        Notify("theme/changed", new { theme = ShellTheme.QueryValue(next) });
        _settingsChild?.Notify("theme/changed", new { theme = ShellTheme.QueryValue(next) });
    }

    private int WorkWidth => _hasWorkArea ? _workArea.Right - _workArea.Left : 0;

    private int WorkHeight => _hasWorkArea ? _workArea.Bottom - _workArea.Top : 0;

    private static nint OnWindowMessage(nint window, uint message, nint wParam, nint lParam)
    {
        if (!LiveWindows.TryGetValue(window, out ShellWindow? shell))
        {
            return DefWindowProc(window, message, wParam, lParam);
        }

        switch (message)
        {
            // 没有非客户区：客户区铺满整个窗口（标题栏与边框都由视觉稿自绘）。
            case WmNcCalcSize:
                return shell.AdjustMaximizedClient(lParam, wParam);

            // 拖动与边缘缩放：窗口没有 caption 后，这些必须由窗口自己判定，
            // 否则标题栏拖不动、边框也拉不动。
            case WmNcHitTest:
                if (shell._settingsOwner is not null) return 1;
                return shell.HitTest(lParam);

            // 网页层在标题栏空白处按下后投递过来：此时才进入系统移动循环。
            case StartDragMessage:
                shell.BeginPendingDrag();
                return 0;

            // 网页层在窗口边缘按下后投递过来：此时才进入系统缩放循环。
            case StartResizeMessage:
                shell.BeginPendingResize();
                return 0;
            case ModalDragMessage:
                shell._modalHost?.BeginDrag();
                return 0;

            case InitializeMessage:
                _ = shell.InitializeWebViewAsync();
                return 0;
            case SettingsPresentMessage:
                _ = shell.PresentSettingsWindowAsync();
                return 0;
            case SettingsPrepareMessage:
                shell.PrepareSettingsWindow();
                return 0;
            case SettingsPrewarmMessage:
                shell.PrewarmSettingsWindow();
                return 0;
            case SettingsRevealMessage:
                shell.RevealSettingsWindow();
                return 0;
            case SettingsSurfaceThemeMessage:
                if (!shell._disposed) shell.ApplySurfaceColor(shell._notifiedTheme);
                return 0;
            case SettingsStartupTimeoutMessage:
                if (!shell._settingsReady && !shell._disposed) shell.FailSettingsInitialization(new TimeoutException());
                return 0;
            case ReplyMessage:
                shell.PostBridgeReplies();
                return 0;
            // 深色设置窗的 DirectComposition 过渡可能短暂露出原生擦除面；
            // 仅设置子窗用主题表面色填充，避免出现默认白底。主窗行为不变。
            case 0x0014: // WM_ERASEBKGND
                if (shell._settingsOwner is not null)
                {
                    shell.PaintSettingsBackground(wParam);
                    return 1;
                }
                return DefWindowProc(window, message, wParam, lParam);
            case WmSize:
                shell.SyncBounds();
                shell.NotifyWindowState();
                return 0;
            case WmEntersizemove:
                shell.BeginSizeMove();
                return 0;
            case WmExitsizemove:
                shell.EndSizeMove();
                return 0;
            case WmDpichanged:
                shell.SyncBounds();
                return shell.OnDpiChanged(message, wParam, lParam);
            case WmGetMinMaxInfo:
                shell.ApplyMinimumSize(lParam);
                return 0;
            case WmSettingChange:
                shell.OnSystemSettingChange(lParam);
                return 0;
            case WmClose:
                shell.TraceSettingsStage("close-request");
                if (shell._settingsOwner is not null && !shell._settingsClosing)
                {
                    shell.Notify("settings/cancel", new { });
                    return 0;
                }
                shell.TraceSettingsStage("close-start");
                shell.SavePlacement();
                shell._settingsChild?.Dispose();
                shell._settingsChild = null;
                shell._modalHost?.Dispose();
                shell._modalHost = null;
                // 先恢复所有者再销毁活动子窗，避免系统在两者之间激活其它应用。
                if (shell._settingsOwner is not null) shell.ReleaseSettingsOwner();
                shell.TraceSettingsStage("owner-released");
                DestroyWindow(window);
                return 0;
            case WmDestroy:
                shell.TraceSettingsStage("destroy-start");
                shell._disposed = true;
                shell._settingsStartupTimeout?.Dispose();
                shell._modalHost?.Dispose();
                shell._modalHost = null;
                shell._controller?.Close();
                shell.TraceSettingsStage("controller-closed");
                shell._controller = null;
                LiveWindows.Remove(window);
                if (shell._settingsOwner is null) shell._bridge.Dispose();
                else shell.ReleaseSettingsOwner();
                shell._window = 0;
                shell.TraceSettingsStage("destroyed");
                shell.ExportSettingsStages();
                if (_messageLoopRunning && LiveWindows.Count == 0)
                {
                    PostQuitMessage(0);
                }

                return 0;
            default:
                return DefWindowProc(window, message, wParam, lParam);
        }
    }

    /// <summary>
    /// WebView2 的原生加载器随包分发在 <c>native</c> 目录，不在应用根目录，
    /// 必须先显式加载，否则 CoreWebView2Environment.CreateAsync 会抛 DllNotFoundException。
    /// </summary>
    private static void EnsureLoaderLoaded()
    {
        lock (LoaderGate)
        {
            if (_loaderModule != 0)
            {
                return;
            }

            string path = Path.Combine(AppContext.BaseDirectory, "native", "WebView2Loader.dll");
            _loaderModule = LoadLibrary(path);
            if (_loaderModule == 0)
            {
                throw new Win32Exception(
                    Marshal.GetLastWin32Error(),
                    $"加载 WebView2 原生加载器失败：{path}");
            }
        }
    }

    private void TraceStartupStage(string stage)
    {
        if (_settingsOwner is null) StartupStageTrace.Current.Record(stage);
    }

    private async Task InitializeWebViewAsync()
    {
        try
        {
            TraceStartupStage("webview-init-start");
            EnsureLoaderLoaded();
            // 显式 --user-data-folder 优先（审计隔离浏览器状态）；显式目录的父目录
            // 可能还存放用户数据，不能按默认规则清理其中的临时会话。
            string userDataFolder = ShellOptions.ResolveWebViewDataFolder(_options.UserDataFolder);
            if (_settingsOwner is null && ShellOptions.ShouldCleanDefaultWebViewSessions(_options.UserDataFolder))
            {
                // 固定会话目录：早期实现按进程号建目录，每次运行都新增一份，
                // 长期使用会堆积成 GB 级的残留（实测 115 个目录 / 1.4 GB）。
                CleanStaleSessions(Path.GetDirectoryName(userDataFolder)!, userDataFolder);
            }
            CoreWebView2EnvironmentOptions environmentOptions = new();
            if (_options.BrowserArguments is { Length: > 0 } browserArguments)
            {
                // 诊断用：直接传入 Chromium 参数，用于对比渲染与内存行为。
                // 注意：实测 WebView2 会覆盖部分 Chromium 开关（例如 --disable-gpu
                // 传入后 GPU 进程仍然存在），因此该入口只适合排查，不保证生效。
                environmentOptions.AdditionalBrowserArguments = browserArguments;
            }

            TraceStartupStage("environment-start");
            _environment = _settingsOwner?._environment ?? await CoreWebView2Environment.CreateAsync(null, userDataFolder, environmentOptions);
            TraceStartupStage("environment-ready");
            // 等待环境期间主窗可能已关闭；不能再用已归零的HWND创建控制器。
            if (_disposed) return;
            if (_settingsOwner is not null) _settingsControllerStartedMilliseconds = _settingsStartupClock.ElapsedMilliseconds;
            TraceSettingsStage("controller-create-start");
            // 分开记录COM调用返回与异步完成，避免把同步阻塞和回调等待混为一段。
            Task<CoreWebView2Controller> controllerCreation = _environment.CreateCoreWebView2ControllerAsync(_window);
            TraceSettingsStage("controller-create-issued");
            _controller = await controllerCreation;
            TraceStartupStage("controller-ready");
            TraceSettingsStage("controller-create-end");
            if (_settingsOwner is not null) _settingsControllerReadyMilliseconds = _settingsStartupClock.ElapsedMilliseconds;
            if (_settingsOwner is not null) _settingsControllerReadyThread = Environment.CurrentManagedThreadId;
            if (_disposed)
            {
                _controller?.Close();
                _controller = null;
                return;
            }

            ApplySurfaceColor(_options.Theme);
            CoreWebView2 webView = _controller.CoreWebView2;
            webView.Settings.AreDefaultContextMenusEnabled = false;
            webView.Settings.IsStatusBarEnabled = false;
            webView.Settings.AreBrowserAcceleratorKeysEnabled = false;
            webView.Settings.AreDevToolsEnabled = true;
            if (_settingsOwner is not null) _settingsScriptRegistrationStartedMilliseconds = _settingsStartupClock.ElapsedMilliseconds;
            TraceSettingsStage("script-register-start");
            await webView.AddScriptToExecuteOnDocumentCreatedAsync(
                (_settingsOwner is null ? "window.__augitNativeModalAvailable=true;window.__augitSettingsWindowAvailable=true;" : "window.__augitSettingsSurface=true;") + "window.__augitErrors=[];"
                + "addEventListener('error',e=>window.__augitErrors.push('error:'+(e.message||'')+' @'+(e.filename||'')+':'+(e.lineno||0)));"
                + "addEventListener('unhandledrejection',e=>window.__augitErrors.push('reject:'+String(e.reason&&e.reason.message||e.reason)));");
            if (_settingsOwner is not null) _settingsScriptRegistrationReadyMilliseconds = _settingsStartupClock.ElapsedMilliseconds;
            TraceSettingsStage("script-register-end");
            TraceStartupStage("script-ready");
            if (_settingsOwner is not null) _settingsScriptReadyThread = Environment.CurrentManagedThreadId;
            // 注册脚本也是异步边界，销毁路径已负责释放控制器，迟到续接不得继续映射或导航。
            if (_disposed) return;
            webView.SetVirtualHostNameToFolderMapping(
                DefaultVirtualHost,
                _options.WebRoot,
                CoreWebView2HostResourceAccessKind.Allow);
            webView.NavigationCompleted += OnNavigationCompleted;
            webView.ProcessFailed += OnProcessFailed;
            webView.WebMessageReceived += OnWebMessageReceived;
            if (_settingsOwner is null) _modalHost = new ShellModalHost(_window, _controller, _environment,
                () => Notify("window/modal-cancel", new { }), () => Notify("window/modal-scale", new { }),
                _options.Dpi is not null || _options.PixelExact);
            // 网页标题同步到窗口标题，便于任务栏与外部工具识别当前场景。
            webView.DocumentTitleChanged += OnDocumentTitleChanged;
            ApplyRasterizationScale();
            SyncBounds();
            if (_settingsOwner is not null) _settingsNavigationStartedMilliseconds = _settingsStartupClock.ElapsedMilliseconds;
            TraceSettingsStage("navigation-start");
            TraceStartupStage("navigation-start");
            webView.Navigate($"https://{DefaultVirtualHost}/{EntryDocument(_settingsOwner is not null)}{BuildQuery()}");
        }
        catch (Exception exception)
        {
            // 正常关闭导致的迟到COM失败不能恢复窗口、通知旧所有者或弹出无主错误框。
            if (_disposed) return;
            if (_settingsOwner is not null) { FailSettingsInitialization(exception); return; }
            _ = MessageBox(_window, ShellFailureText.Startup(exception, interfaceOnly: true), "Augit UI Failed to Load", 0x00000010);
        }
    }

    /// <summary>
    /// 把主题对应的窗口表面色交给 WebView2（<c>DefaultBackgroundColor</c>）。
    /// 取色规则见 <see cref="ShellTheme.SurfaceColor"/>；控制器尚未创建时静默跳过
    /// （创建时还会再设一次，见 <c>CreateWebViewAsync</c>）。
    /// </summary>
    private void ApplySurfaceColor(string? theme)
    {
        if (_controller is null)
        {
            return;
        }

        (int r, int g, int b) = ShellTheme.SurfaceColor(theme ?? "Light");
        _controller.DefaultBackgroundColor = System.Drawing.Color.FromArgb(r, g, b);
    }

    private void OnNavigationCompleted(object? sender, CoreWebView2NavigationCompletedEventArgs eventArgs)
    {
        try
        {
            if (_disposed)
            {
                return;
            }
            if (eventArgs.IsSuccess)
            {
                TraceStartupStage("navigation-completed");
                return;
            }
            if (_settingsOwner is not null) { FailSettingsInitialization(new InvalidOperationException("设置导航失败。")); return; }

            _ = MessageBox(
                _window,
                ShellFailureText.Navigation(eventArgs.WebErrorStatus.ToString(), _options.WebRoot),
                "Augit",
                0x00000010);
        }
        catch (Exception exception)
        {
            AugitLog.Error("navigation-completed", exception);
        }
    }

    private void OnProcessFailed(object? sender, CoreWebView2ProcessFailedEventArgs eventArgs)
    {
        if (_disposed)
        {
            return;
        }
        AugitLog.Error(
            $"webview2-process-failed kind={eventArgs.ProcessFailedKind} reason={eventArgs.Reason} exitCode={eventArgs.ExitCode}",
            null);
        if (_settingsOwner is not null) { FailSettingsInitialization(new InvalidOperationException("设置渲染进程失败。")); return; }

        _ = MessageBox(
            _window,
            ShellFailureText.Renderer(eventArgs.ProcessFailedKind.ToString(), eventArgs.Reason.ToString()),
            "Augit",
            0x00000010);
    }

    // 独立设置复用共享表单，但不经过主界面的终端和预览资源入口。
    internal static string EntryDocument(bool settingsSurface) => settingsSurface ? "settings-surface.html" : "index.html";

    private string BuildQuery()
    {
        if (_settingsOwner is not null) return "?surface=settings&theme=" + ShellTheme.QueryValue(_options.Theme ?? "Light");
        List<string> parts = [];
        if (_options.Scene is { Length: > 0 } scene)
        {
            parts.Add($"scene={Uri.EscapeDataString(scene)}");
        }

        if (_options.Welcome)
        {
            parts.Add("welcome=1");
        }

        if (_options.Theme is { Length: > 0 } theme)
        {
            // 网页层的主题契约是小写（见 ShellTheme.QueryValue）：设置里的取值是
            // System/Light/Dark，不归一化会让 theme=Dark 认不出来，深色主题在真实应用里失效。
            parts.Add($"theme={Uri.EscapeDataString(ShellTheme.QueryValue(theme))}");
        }

        if (_options.OpenDocument is { Length: > 0 } document)
        {
            parts.Add($"open={Uri.EscapeDataString(document)}");
        }

        if (_options.BlameDocument is { Length: > 0 } blame)
        {
            parts.Add($"blame={Uri.EscapeDataString(blame)}");
        }

        if (_options.FileHistoryDocument is { Length: > 0 } fileHistory)
        {
            parts.Add($"file-history={Uri.EscapeDataString(fileHistory)}");
        }

        if (_options.ConflictDocument is { Length: > 0 } conflict)
        {
            parts.Add($"conflict={Uri.EscapeDataString(conflict)}");
        }

        if (_options.DiffDocument is { Length: > 0 } diff)
        {
            parts.Add($"diff={Uri.EscapeDataString(diff)}");
        }

        if (_options.NoSessionRestore)
        {
            parts.Add("no-session-restore=1");
        }

        return parts.Count == 0 ? string.Empty : "?" + string.Join('&', parts);
    }

    /// <summary>
    /// 像素对照模式：把 WebView2 的栅格化比例固定为 1，使一个 CSS 像素对应一个物理像素，
    /// 从而能与 HTML 视觉稿的截图逐像素比较。正常运行保持跟随显示器缩放。
    /// </summary>
    /// <summary>
    /// 处理网页层请求。
    /// 关键约束：桥接方法可能是异步的，await 之后延续不一定回到 UI 线程；
    /// 而 PostWebMessageAsJson 只能在 UI 线程调用，否则抛
    /// "CoreWebView2 members can only be accessed from the UI thread"。
    /// 因此响应经自定义窗口消息投回 UI 线程后再发送。
    /// </summary>
    private async void OnWebMessageReceived(object? sender, CoreWebView2WebMessageReceivedEventArgs eventArgs)
    {
        try
        {
            await HandleWebMessageAsync(sender, eventArgs);
        }
        catch (Exception exception)
        {
            // async void 事件处理器不得把异常抛回消息循环，否则整个进程会被终止。
            AugitLog.Error("web-message-handler", exception);
        }
    }

    private async Task HandleWebMessageAsync(object? sender, CoreWebView2WebMessageReceivedEventArgs eventArgs)
    {
        if (sender is not CoreWebView2 || _disposed)
        {
            return;
        }

        string response;
        try { if (await TryHandleSettingsMessageAsync(eventArgs.WebMessageAsJson)) return; }
        catch (JsonException) { } // 格式错误仍走桥接原有的稳定错误响应。
        if (ShellModalRequest.TryParse(eventArgs.WebMessageAsJson, out ShellModalRequest? request))
        {
            long id = request!.Id;
            string method = request.Method;
            try
            {
                if (_modalHost is null || _controller is null) throw new InvalidOperationException("模态宿主尚未就绪。");
                ShellModalHost modalHost = _modalHost;
                if (method == "window/modal-present")
                {
                    GetClientRect(_window, out Rect viewport);
                    if (_modalHost.Active)
                    {
                        viewport.Right = _controller.Bounds.Width;
                        viewport.Bottom = _controller.Bounds.Height;
                    }
                    double scale = _controller.RasterizationScale;
                    ShellModalPresentation presentation = request.Presentation(viewport.Right, viewport.Bottom, scale);
                    await modalHost.PresentAsync(presentation.Key, presentation.Title, presentation.Ancestors, presentation.Clip, presentation.Radius, scale, viewport.Right, viewport.Bottom);
                }
                else if (method == "window/modal-close") await _modalHost.CloseAsync();
                else if (method == "window/modal-refresh") await modalHost.RefreshSnapshotAsync(request.SnapshotDepth());
                else if (method == "window/modal-cover") await modalHost.CoverCaptureAsync();
                else if (method == "window/modal-uncover") modalHost.HideCaptureCover();
                else if (method == "window/modal-drag") _ = PostMessage(_window, ModalDragMessage, 0, 0);
                if (_disposed || _window == 0) return;
                response = JsonSerializer.Serialize(new { id, result = modalHost.State() });
            }
            catch (Exception exception) when (exception is ArgumentException or InvalidOperationException or COMException or Win32Exception)
            {
                response = JsonSerializer.Serialize(new { id, error = "无法打开独立模态窗口。" });
            }
        }
        else response = await _bridge.HandleAsync(eventArgs.WebMessageAsJson, CancellationToken.None);
        if (_disposed || _window == 0)
        {
            return;
        }

        // 响应字符串放在托管队列里，只用消息做唤醒，避免跨线程封送字符串。
        lock (_pendingReplies)
        {
            _pendingReplies.Enqueue(response);
        }

        _ = PostMessage(_window, ReplyMessage, 0, 0);
    }

    /// <summary>
    /// 向网页层推送一个事件。复用回复队列：事件不带 id，
    /// 网页层按 id 匹配请求，因此两者不会互相干扰。
    /// 可从任意线程调用。
    /// </summary>
    internal void Notify(string kind, object payload)
    {
        if (_disposed || _window == 0)
        {
            return;
        }

        string json = JsonSerializer.Serialize(new { @event = kind, payload });
        lock (_pendingReplies)
        {
            _pendingReplies.Enqueue(json);
        }

        _ = PostMessage(_window, ReplyMessage, 0, 0);
    }

    /// <summary>在 UI 线程上把桥接响应发回网页层。</summary>
    private void PostBridgeReplies()
    {
        while (true)
        {
            string response;
            lock (_pendingReplies)
            {
                if (_pendingReplies.Count == 0)
                {
                    return;
                }

                response = _pendingReplies.Dequeue();
            }

            if (_disposed || _controller?.CoreWebView2 is not { } webView)
            {
                return;
            }

            webView.PostWebMessageAsJson(response);
        }
    }

    /// <summary>把网页标题同步到窗口标题，便于任务栏识别当前场景。</summary>
    private void OnDocumentTitleChanged(object? sender, object eventArgs)
    {
        // 该事件的参数类型没有公开的强类型成员，只能按属性名取值。
        string? title = eventArgs?.GetType().GetProperty("Title")?.GetValue(eventArgs) as string;
        if (string.IsNullOrWhiteSpace(title))
        {
            return;
        }

        _ = SetWindowText(_window, title);
    }

    /// <summary>
    /// 设定 WebView2 的栅格化比例。
    /// 审计用 --dpi 覆盖逻辑 DPI 时把比例固定为 dpi/96，使界面按真实字宽字高排布；
    /// --pixel-exact 则固定为 1，用于一个 CSS 像素对应一个物理像素的对照。
    /// 两者都关闭监视器缩放跟随，避免外接显示器时比例被改写。
    /// 该覆盖只作用于本进程，不修改注册表或系统显示设置。
    /// </summary>
    private void ApplyRasterizationScale()
    {
        if (_controller is null)
        {
            return;
        }

        if (_options.Dpi is { } dpi)
        {
            _controller.ShouldDetectMonitorScaleChanges = false;
            _controller.RasterizationScale = dpi / 96.0;
            return;
        }

        if (_options.PixelExact)
        {
            _controller.ShouldDetectMonitorScaleChanges = false;
            _controller.RasterizationScale = 1.0;
        }
    }

    /// <summary>
    /// 限制窗口最小尺寸，避免拖到布局容不下的尺寸。
    /// MinTrackSize 使用物理像素，因此按生效 DPI（显式覆盖或系统 DPI）换算。
    /// </summary>
    private void ApplyMinimumSize(nint lParam)
    {
        if (lParam == 0)
        {
            return;
        }

        MinMaxInfo info = Marshal.PtrToStructure<MinMaxInfo>(lParam);
        PhysicalSize minimum = ShellWindowSizing.MinimumWindow(_effectiveDpi, WorkWidth, WorkHeight);
        info.MinTrackSize = new ShellPoint
        {
            X = minimum.Width,
            Y = minimum.Height,
        };
        Marshal.StructureToPtr(info, lParam, fDeleteOld: false);
    }

    /// <summary>
    /// 把当前窗口摆放写回设置（§6.6「已恢复窗口尺寸不得被默认值覆盖」）。
    /// 物理像素换算成逻辑单位保存，显示器 DPI 变化后尺寸仍然正确；
    /// 只取还原矩形，最大化/最小化状态单独记录，还原时才能得到正确尺寸。
    /// 审计运行（显式场景、DPI 或尺寸）不写设置，避免污染用户窗口。
    /// </summary>
    private void SavePlacement()
    {
        if (!_persistPlacement || _window == 0)
        {
            return;
        }

        WindowPlacement placement = new() { Length = (uint)Marshal.SizeOf<WindowPlacement>() };
        if (!GetWindowPlacement(_window, ref placement))
        {
            return;
        }

        Rect bounds = placement.NormalPosition;
        int physicalWidth = bounds.Right - bounds.Left;
        int physicalHeight = bounds.Bottom - bounds.Top;
        // 尺寸装不下布局时不写入：一次异常的小窗口不应该毁掉上一次保存的可用尺寸
        // （退役的旧原生界面也是这个行为）。
        PhysicalSize minimum = ShellWindowSizing.MinimumWindow(_effectiveDpi, WorkWidth, WorkHeight);
        if (physicalWidth < minimum.Width || physicalHeight < minimum.Height)
        {
            return;
        }

        WindowPlacementSettings saved = new()
        {
            Left = ShellWindowSizing.ToLogical(bounds.Left, _effectiveDpi),
            Top = ShellWindowSizing.ToLogical(bounds.Top, _effectiveDpi),
            Width = ShellWindowSizing.ToLogical(physicalWidth, _effectiveDpi),
            Height = ShellWindowSizing.ToLogical(physicalHeight, _effectiveDpi),
            IsMaximized = placement.ShowCommand == SwShowMaximized,
        };

        try
        {
            // 读改写：设置文件同时存主题、最近工作区、打开的文件，不能整体覆盖。
            ApplicationSettings current = _settingsStore.LoadAsync(CancellationToken.None).GetAwaiter().GetResult();
            _settingsStore.SaveAsync(current with { Window = saved }, CancellationToken.None).GetAwaiter().GetResult();
        }
        catch (Exception)
        {
            // 关闭阶段任何写盘失败都不影响退出（这里是窗口过程，抛出去会在退出时弹错误框），
            // 下次启动沿用上一次保存的位置。
        }
    }

    private void BeginSizeMove()
    {
        _inSizeMove = true;
        _sizeMoveDpi = _effectiveDpi;
        _pendingDpiSize = null;
        _sizeMoveClient = GetClientRect(_window, out Rect client) && client.Right > 0 && client.Bottom > 0
            ? new PhysicalSize(client.Right, client.Bottom)
            : default;
    }

    private void EndSizeMove()
    {
        _inSizeMove = false;
        PhysicalSize? pending = _pendingDpiSize;
        _pendingDpiSize = null;
        if (pending is not { } target || _window == 0 || !GetWindowRect(_window, out Rect current))
        {
            return;
        }

        // 真实拖动结束后再改尺寸：在移动循环内部重设尺寸会被系统下一次
        // WM_WINDOWPOSCHANGING 覆盖，实测两个方向会得到不一致的尺寸。
        WindowFrameRect desired = new(
            current.Left,
            current.Top,
            current.Left + target.Width,
            current.Top + target.Height);
        if (TryGetMonitorWorkArea(out WindowFrameRect work))
        {
            desired = ShellModalGeometry.Fit(desired, work);
        }

        _ = SetWindowPos(
            _window,
            0,
            desired.Left,
            desired.Top,
            desired.Right - desired.Left,
            desired.Bottom - desired.Top,
            SwpNozorder | SwpNoactivate);
    }

    /// <summary>
    /// 显示器 DPI 变化时更新生效 DPI。显式 <c>--dpi</c> 与 <c>--pixel-exact</c> 已经把
    /// WebView2 的栅格化比例固定住并关闭了监视器缩放跟随，此时不得改写。
    /// 普通启动按旧/新 DPI 重新计算物理尺寸，保持逻辑视口；只交给默认过程会让
    /// 小窗口被新 DPI 的最小尺寸夹住，跨屏后逻辑尺寸缩小。
    /// </summary>
    private nint OnDpiChanged(uint message, nint wParam, nint lParam)
    {
        if (_options.Dpi is not null || _options.PixelExact || _window == 0)
        {
            return DefWindowProc(_window, message, wParam, lParam);
        }

        int dpi = (int)GetDpiForWindow(_window);
        if (dpi <= 0 || dpi == _effectiveDpi)
        {
            return DefWindowProc(_window, message, wParam, lParam);
        }

        int previousDpi = _effectiveDpi;
        _effectiveDpi = dpi;
        if (lParam == 0 || IsMaximized() || IsIconic(_window))
        {
            return DefWindowProc(_window, message, wParam, lParam);
        }

        PhysicalSize target;
        if (_inSizeMove && _sizeMoveDpi > 0 && _sizeMoveClient.Width > 0 && _sizeMoveClient.Height > 0)
        {
            // 拖动开始时记录的是旧 DPI 下的逻辑尺寸；跨多个屏时始终以它为基准。
            target = ShellWindowSizing.ScaleForDpiChange(
                _sizeMoveClient.Width,
                _sizeMoveClient.Height,
                _sizeMoveDpi,
                dpi);
        }
        else
        {
            if (!GetWindowRect(_window, out Rect current) || current.Right <= current.Left || current.Bottom <= current.Top)
            {
                return DefWindowProc(_window, message, wParam, lParam);
            }

            target = ShellWindowSizing.ScaleForDpiChange(
                current.Right - current.Left,
                current.Bottom - current.Top,
                previousDpi,
                dpi);
        }

        if (_inSizeMove)
        {
            // 不能在移动循环内直接改尺寸：系统的下一次位置计算会覆盖它。
            _pendingDpiSize = target;
            return 0;
        }

        if (!GetWindowRect(_window, out Rect currentRect)
            || currentRect.Right <= currentRect.Left
            || currentRect.Bottom <= currentRect.Top)
        {
            return DefWindowProc(_window, message, wParam, lParam);
        }

        WindowFrameRect desired = new(
            currentRect.Left,
            currentRect.Top,
            currentRect.Left + target.Width,
            currentRect.Top + target.Height);
        if (TryGetMonitorWorkArea(out WindowFrameRect work))
        {
            desired = ShellModalGeometry.Fit(desired, work);
        }

        _ = SetWindowPos(
            _window,
            0,
            desired.Left,
            desired.Top,
            desired.Right - desired.Left,
            desired.Bottom - desired.Top,
            SwpNozorder | SwpNoactivate);
        return 0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ShellPoint
    {
        public int X;
        public int Y;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MinMaxInfo
    {
        public ShellPoint Reserved;
        public ShellPoint MaxSize;
        public ShellPoint MaxPosition;
        public ShellPoint MinTrackSize;
        public ShellPoint MaxTrackSize;
    }

    // NCCALCSIZE_PARAMS：前三个矩形依次是「建议的新窗口矩形」「变化前的窗口矩形」「变化前的客户区矩形」。
    [StructLayout(LayoutKind.Sequential)]
    private struct NcCalcSizeParams
    {
        public Rect Window;
        public Rect Before;
        public Rect After;
        public ShellPoint Position;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MonitorInfo
    {
        public int Size;
        public Rect Monitor;
        public Rect Work;
        public uint Flags;
    }

    [DllImport("user32.dll")]
    private static extern bool IsZoomed(nint window);

    [DllImport("user32.dll")]
    private static extern bool GetCursorPos(out ShellPoint point);

    [DllImport("user32.dll")]
    private static extern uint GetDoubleClickTime();

    [DllImport("user32.dll")]
    private static extern bool IsIconic(nint window);

    [DllImport("user32.dll")]
    private static extern bool ReleaseCapture();

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "SendMessageW")]
    private static extern nint SendMessage(nint window, uint message, nint wParam, nint lParam);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "LoadImageW", SetLastError = true)]
    private static extern nint LoadImage(nint instance, nint name, uint type, int width, int height, uint flags);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "LoadIconW", SetLastError = true)]
    private static extern nint LoadIcon(nint instance, nint name);

    [DllImport("user32.dll")]
    private static extern nint MonitorFromWindow(nint window, int flags);

    [DllImport("user32.dll")]
    private static extern nint MonitorFromPoint(ShellPoint point, int flags);

    private delegate bool MonitorEnumProc(nint monitor, nint hdc, nint rect, nint data);

    [DllImport("user32.dll")]
    private static extern bool EnumDisplayMonitors(nint hdc, nint clip, MonitorEnumProc callback, nint data);

    [DllImport("shcore.dll")]
    private static extern int GetDpiForMonitor(nint monitor, int dpiType, out uint dpiX, out uint dpiY);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "GetMonitorInfoW")]
    private static extern bool GetMonitorInfo(nint monitor, ref MonitorInfo info);

    private void SyncBounds()
    {
        _modalHost?.SyncOwnerSnapshot();
        if (_controller is null || _window == 0 || _modalHost?.Active == true)
        {
            return;
        }

        if (!GetClientRect(_window, out Rect bounds))
        {
            return;
        }

        System.Drawing.Rectangle nextBounds = new(
            0,
            0,
            bounds.Right - bounds.Left,
            bounds.Bottom - bounds.Top);
        // 相同尺寸无需重新提交；设置首次显现时的重复赋值可能触发一次空白合成。
        if (_controller.Bounds != nextBounds) _controller.Bounds = nextBounds;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "RegisterClassExW", SetLastError = true)]
    private static extern ushort RegisterClassEx(ref WindowClass windowClass);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "CreateWindowExW", SetLastError = true)]
    private static extern nint CreateWindowEx(int exStyle, string className, string windowName, int style,
        int x, int y, int width, int height, nint parent, nint menu, nint instance, nint parameter);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "DefWindowProcW")]
    private static extern nint DefWindowProc(nint window, uint message, nint wParam, nint lParam);

    [DllImport("user32.dll")]
    private static extern bool DestroyWindow(nint window);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "GetMessageW")]
    private static extern int GetMessage(out NativeMessage message, nint window, uint filterMin, uint filterMax);

    [DllImport("user32.dll")]
    private static extern bool TranslateMessage(ref NativeMessage message);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "DispatchMessageW")]
    private static extern nint DispatchMessage(ref NativeMessage message);

    [DllImport("user32.dll")]
    private static extern void PostQuitMessage(int exitCode);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "PostMessageW", SetLastError = true)]
    private static extern bool PostMessage(nint window, uint message, nint wParam, nint lParam);

    [DllImport("user32.dll")]
    private static extern bool ShowWindow(nint window, int command);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool SetWindowPos(nint window, nint insertAfter, int x, int y, int width, int height, int flags);

    [DllImport("user32.dll")]
    private static extern bool GetClientRect(nint window, out Rect rect);
    [DllImport("gdi32.dll")]
    private static extern nint CreateSolidBrush(uint color);
    [DllImport("user32.dll")]
    private static extern int FillRect(nint hdc, ref Rect rect, nint brush);
    [DllImport("gdi32.dll")]
    private static extern bool DeleteObject(nint handle);

    [DllImport("user32.dll")]
    private static extern bool GetWindowRect(nint window, out Rect rect);

    [DllImport("user32.dll")]
    private static extern uint GetDpiForSystem();

    [DllImport("user32.dll")]
    private static extern int GetSystemMetrics(int index);

    [DllImport("user32.dll")]
    private static extern bool GetWindowPlacement(nint window, ref WindowPlacement placement);

    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(nint window);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "SystemParametersInfoW", SetLastError = true)]
    private static extern bool SystemParametersInfo(uint action, uint parameter, ref Rect value, uint flags);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "SetWindowTextW")]
    private static extern bool SetWindowText(nint window, string text);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "LoadCursorW")]
    private static extern nint LoadCursor(nint instance, int cursor);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, EntryPoint = "LoadLibraryW", SetLastError = true)]
    private static extern nint LoadLibrary(string path);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, EntryPoint = "GetModuleHandleW")]
    private static extern nint GetModuleHandle(string? name);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, EntryPoint = "MessageBoxW")]
    private static extern int MessageBox(nint window, string text, string caption, uint type);

    // WINDOWPLACEMENT 必须带 Length 字段，否则 GetWindowPlacement 返回失败。
    [StructLayout(LayoutKind.Sequential)]
    private struct WindowPlacement
    {
        public uint Length;
        public uint Flags;
        public uint ShowCommand;
        public ShellPoint MinimumPosition;
        public ShellPoint MaximumPosition;
        public Rect NormalPosition;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Rect
    {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeMessage
    {
        public nint Window;
        public uint Message;
        public nint WParam;
        public nint LParam;
        public uint Time;
        public int PointX;
        public int PointY;
        public uint Private;
    }

    // WNDCLASSEXW 的字段顺序必须完整（含末尾的 hIconSm），否则 RegisterClassExW 返回
    // ERROR_INVALID_PARAMETER。x64 上该结构为 80 字节。
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WindowClass
    {
        public uint Size;
        public uint Style;
        public nint WindowProcedure;
        public int ClassExtraBytes;
        public int WindowExtraBytes;
        public nint Instance;
        public nint Icon;
        public nint Cursor;
        public nint Background;
        public string? MenuName;
        public string ClassName;
        public nint SmallIcon;
    }

    private delegate nint WindowProcedure(nint window, uint message, nint wParam, nint lParam);
}
