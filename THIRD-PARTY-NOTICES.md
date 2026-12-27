# 第三方依赖说明

本文件记录 Augit 首版直接依赖的用途、运行时成本、替代方案、许可证和移除条件，实际分发时还必须附带依赖原始许可证文本。

已移除的依赖不再列在此处，历史决策见 `docs/architecture.md`。2026-12-27 起当前技术基线是 Rust 原生 Win32 外壳 + WebView2（`webview2-com` 直接绑定系统运行时），界面本体为 `web/` 下的 HTML、CSS 和 JavaScript。原 C#/.NET 10 实现保留在 `src/` 作迁移对照，不再随 Rust 构建分发。

## Microsoft.Web.WebView2 1.0.3650.58

- 用途：作为 Augit 主界面的宿主进程。界面本体是 `web/` 下的 HTML、CSS 和 JavaScript，主窗口创建时即加载 `web/index.html`，因此 WebView2 是必需依赖而非可选加速项。
- 运行时成本：主窗口显示后常驻一组 WebView2 浏览器进程；实测 1180x800 窗口下共 6 个 WebView2 进程，进程树 Working Set 约 464 MB，主进程约 62 MB。这是当前技术基线接受的内存代价。
- 替代方案：原生 Win32 自绘正文已被否决，无法在同等成本下复原 `docs/ux-mockups/` 的视觉稿；WPF、WinForms 或 Electron 会引入更大的体积与内存开销，且已经过用户确认排除。
- 许可证：BSD-3-Clause。
- 移除条件：出现能在相同视觉还原度下显著降低常驻内存的受支持渲染宿主，且经用户确认切换技术栈。

## xterm.js 6.0.0（Augit DOM格宽补丁）

- 用途：在内置终端面板中处理 ANSI 控制序列、键盘输入、选择复制和 2000 行滚动缓冲，不承担 Shell 或进程管理。
- 运行时成本：发布产物增加 `web/vendor/xterm/xterm.js`（`489227` 字节）和 `xterm.css`（`7112` 字节），只在用户打开内置终端时加载，不创建独立进程。
- 替代方案：自行实现终端协议和渲染会显著做重并增加兼容风险；直接嵌入 Windows Terminal 没有稳定的受支持宿主接口。
- 许可证：MIT。
- 移除条件：内置终端被取消，或者 Windows 提供可嵌入、同等兼容且资源成本更低的稳定原生终端控件。

- 本地补丁：tools/audit/patch-xterm-cell-width.cjs 从保留的上游原包校验 SHA256 后生成七个定点替换，新增 augitCellWidth 和 augitCellHeight 选项；0 保持上游行为，正数指定逻辑格尺寸。只支持当前内置 DOM 渲染器，不适用于未集成的 Canvas/WebGL addon。体积增加564字节，无新依赖、进程或定时器。字体未实际加载或使用其他字体时不启用。公开 letterSpacing 取整到设备像素，不能表示175%下所需的小数补偿；直接缩放字形会改变墨迹，因此不采用。上游提供等效稳定格宽接口时删除补丁；升级时必须重新审查锚点、哈希及网格回归。

## @xterm/addon-fit 0.11.0

- 用途：按终端面板尺寸计算终端行列并触发尺寸同步，避免依赖 xterm.js 私有接口。
- 运行时成本：发布产物增加 `web/vendor/xterm/addon-fit.js`（`1521` 字节）的按需 JavaScript，不创建进程、不常驻后台。
- 替代方案：自行按字体测量估算行列会产生缩放和高 DPI 偏差；调用 xterm.js 私有接口会使锁定版本升级不稳定。
- 许可证：MIT。
- 移除条件：xterm.js 提供稳定的内置尺寸适配接口，或者终端宿主不再需要动态调整尺寸。

## ripgrep 15.2.0

- 用途：按需执行文件名搜索和全仓文本搜索，不建立索引。
- 运行时成本：仅在搜索期间创建独立 `rg.exe` 进程，取消、超时或达到结果上限后立即结束。
- 替代方案：自行递归搜索会增加复杂度和性能风险；Windows Search 无法保证仓库语义和可移植性。
- 许可证：MIT 或 Unlicense 双许可证。
- 移除条件：无法满足进程回收或性能指标，或者平台提供同等语义且更轻的稳定能力。

## JetBrains Mono 2.304

- 用途：随包提供只读正文、Diff、冲突、代码块及终端的默认等宽字体，使未安装系统字体的机器也能使用参考外观。来源为独立开源仓库 https://github.com/JetBrains/JetBrainsMono/tree/v2.304，不读取 PyCharm 安装目录。
- 运行时成本：四种字形的 WOFF2 共 380768 字节，按实际字重和斜体使用加载；不联网、不创建进程。许可证原文随包，资产的版本、来源、大小和 SHA256 记录在 `tools/runtime-assets.lock.json`。
- 替代方案：用户仍可选择已安装等宽字体；资源不可用时使用 Cascadia Mono、Consolas 或 Courier New，并在恢复参考外观时显示实际选择。
- 许可证：SIL Open Font License 1.1，附 `web/vendor/jetbrains-mono/OFL.txt` 和发布目录 `licenses/JetBrainsMono-OFL.txt`。
- 移除条件：产品不再需要独立于系统安装提供参考等宽字形，或替代字体在已登记场景中通过同字体验收。移除时保留已保存的用户字体设置并显示实际回退。

## MSTest 4.0.2

- 用途：执行核心规则、基础设施和原生 Win32 烟雾测试。
- 运行时成本：仅用于开发和测试，不进入发布产物。
- 替代方案：xUnit.net 或 NUnit，需要迁移测试与重新验证工具链。
- 许可证：MIT。
- 移除条件：项目统一迁移到其他受支持的测试框架。

## Inno Setup 7.1.0

- 用途：仅在发布构建时生成 Windows 小型联网安装器，并实现可选 PATH、资源管理器入口、运行时检测和卸载；通过 `Tools.InnoSetup` NuGet 包锁定编译器版本。
- 运行时成本：不进入便携版运行路径，也不创建常驻进程；安装器自身包含 Inno Setup 引擎，构建机额外下载约 21 MB 的工具包。
- 替代方案：MSIX 不适合当前可选系统 PATH、资源管理器入口和缺失运行时安装流程；WiX 会增加工具链和安装定义复杂度；自研安装器风险与维护成本更高。
- 许可证：Inno Setup License；`Tools.InnoSetup` 包的其他支持文件声明为公有领域。
- 移除条件：不再提供安装版，或者 Windows 官方安装技术能以更低构建与维护成本完整覆盖当前安装行为。

## Rust 直接依赖

下列依赖由 `Cargo.lock` 锁定版本并静态链接进 `Augit.exe`；用途、成本、替代方案与移除条件详见 `docs/rust-rewrite.md` §4。构建机与测试机另需 Rust 工具链（MIT OR Apache-2.0）、MSVC Build Tools 与 Windows SDK（Microsoft 许可）；它们不进入便携包。

| 依赖 | 版本基线 | 用途 | 许可证 |
| --- | --- | --- | --- |
| `serde` / `serde_json` | 1.0.230 / 1.0.157 | 设置、Git 模型与桥接 JSON | MIT OR Apache-2.0 |
| `windows` | 0.62.2 | 最小 Win32/COM API 声明 | MIT OR Apache-2.0 |
| `webview2-com` / `webview2-com-sys` | 0.39.1 | WebView2 环境、控制器、事件与静态 Loader | MIT |
| `notify` | 8.2.2 | 工作区与 `.git` 元数据监听 | CC0-1.0 |
| `regex` | 1.13.2 | 文本规则与更新订阅解析 | MIT OR Apache-2.0 |
| `chrono` | 0.4.46 | Git 日期解析与本地时间显示 | MIT OR Apache-2.0 |
| `base64` / `hex` / `sha2` / `p256` | 0.22.1 / 0.4.3 / 0.10.9 / 0.13.2 | 图片 data URL、摘要与更新清单 ECDSA P-256 验签 | MIT OR Apache-2.0；`p256` 为 Apache-2.0 OR MIT |
| `embed-resource`（仅构建） | 3.0.12 | 嵌入 Windows 图标与版本资源 | MIT |
| `tempfile`（仅测试） | 3.x | 测试临时目录自动清理 | MIT OR Apache-2.0 |

更新校验使用系统 WinHTTP 与 `%SystemRoot%\System32\tar.exe`，未新增 HTTP 或 ZIP crate。`webview2-com` 不随包提供独立 WebView2 Runtime，运行前提仍是系统 Microsoft Edge WebView2 Runtime；历史 NuGet 包中的 WebView2 Runtime 许可证文本继续随便携包分发。
