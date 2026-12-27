# Augit 架构说明

本文规定 Rust 重写后的技术方案，只实现[产品规格](product-spec.md)，不新增或削减产品能力。界面结构、视觉和交互以[UX/UI 规格](ux-spec.md)、[统一设计系统](design-system.md)及 `web/` 前端为准；迁移范围、依赖登记与验证边界见 [Rust 重写说明](rust-rewrite.md)。

## 1. 技术基线

- 2026-12-27 用户明确要求用 Rust 重写 Augit，技术栈由原 C# / .NET 10 切换为 **Rust stable（MSVC，x64）**。发布产物为单个 `Augit.exe`，静态链接 MSVC CRT，不依赖 .NET 或 Visual C++ Redistributable。
- 界面本体仍是随程序分发的 HTML、CSS、JavaScript，位于 `web/`。主界面不使用 WPF、WinForms、Avalonia 或其他 GUI 框架；Rust 外壳只负责 Win32 窗口、WebView2 承载、本地 Git/文件/终端能力和消息桥。
- WebView2 通过 `webview2-com 0.39.1`（底层 `webview2-com-sys` 静态链接 `WebView2LoaderStatic.lib`）直接创建，不额外分发 `WebView2Loader.dll`。系统 Microsoft Edge WebView2 Runtime 是唯一常驻渲染前提。
- `web/` 资源由 WebView2 `SetVirtualHostNameToFolderMapping("augit.local", web_root, Allow)` 只读映射，导航到 `https://augit.local/index.html?...`；不使用 `file://`，不把资源释放到临时目录。界面资源由 WebView2 按需读取。
- `docs/ux-mockups/` 与 `web/src/` 共享的 `mockup.js`、`mockup.css`、`current-find.js`、`image-preview.js` 必须字节一致，由 `tools/audit/verify-ui-assets.ps1` 校验；不修改视觉稿迁就实现。
- 前端不引入构建链、包管理运行时或 Node.js 运行时；`web/` 按源码原样分发。随包维护 xterm.js `6.0.0`、`@xterm/addon-fit` `0.11.0`、JetBrains Mono `2.304`、ripgrep `15.2.0` 的版本、哈希与许可证，来源见 `tools/runtime-assets.lock.json` 与 `THIRD-PARTY-NOTICES.md`。
- 原 C# 实现保留在 `src/`、`tests/` 作为迁移对照，不参与 Cargo 构建、CI 或发布；原 `Augit.slnx` 与 dotnet 构建树不再代表当前产品。

## 2. Crate 边界

- `crates/augit-core`：纯领域规则，不访问文件系统、进程或界面。包括文档分类与编码、UTF-8/UTF-16/UTF-32 解码、图片格式签名与 PNG/JPEG/BMP 尺寸、JSON 严格格式化与错误行列、换行检测、工作区路径与自然排序、搜索模型、Git 模型/版本/Conventional Commits 校验/统一 Diff 与词级 Diff 解析。
- `crates/augit-infrastructure`：
  - `documents` / `files` / `watchers`：只读文档读取、固定盘与链接安全规则、工作区目录枚举、`notify` 文件事件 20ms 合并；
  - `search`：ripgrep 进程、参数映射、30/1000 结果上限、1001 截断、15 秒超时、取消与 Job Object 进程树清理；
  - `settings`：`%LOCALAPPDATA%\Augit\settings.json` 原子读写、外观迁移、会话/布局归属与校验；
  - `interop`：Win32 剪贴板、ShellExecuteW 外部程序/资源管理器/终端/新窗口、回收站、按工作区路径命名的单实例映射；
  - `git`：Git 定位与版本门槛、命令执行（工作目录、输出上限、只读 30 秒超时、写/网络仅主动取消、进程树终止、脱敏）、仓库/状态/历史/blame/文件历史/diff/提交/引用/远端/操作会话/冲突/暂存/工作树/回滚、`.git` 元数据 50ms 监听；
  - `terminal`：ConPTY、`STARTUPINFOEX` 属性列表、Job Object `KILL_ON_JOB_CLOSE`、输出缓冲与 UTF-16 游标、Shell 解析、工作区会话锁；
  - `updates`：SemVer、Atom 源、ECDSA P-256 清单验签、WinHTTP 下载、大小/SHA-256、PE ProductVersion 探测、安全 ZIP 解压与暂存。
- `crates/augit-shell`：命令行与启动解析、Win32 无边框窗口与 DPI/窗口摆放、WebView2 宿主、主题、单实例、启动/设置追踪、更新替换器、网页消息桥与各能力域处理器。

## 3. 网页消息桥

- 网页发送 `{ id, method, params }`，通常经 `window.chrome.webview.postMessage(JSON.stringify(...))`。外壳接受 WebView2 返回的 JSON 字符串或字符串化 JSON，并回传 `{ id, result }` 或 `{ id, error }`。
- 外壳主动事件为 `{ event, payload }`，不带 `id`；网页据此与请求应答区分。已知事件包括 `workspace-changed`（`{files, gitMetadata}`）、`window/state`（`{maximized, minimized}`）、`theme/changed`（`{theme}`）。
- `crates/augit-shell/src/bridge.rs` 统一解析、校验 `method`、按 `BridgeHandler` 分组分发并序列化应答。处理器位于 `handlers/workspace.rs`、`git.rs`、`terminal.rs`、`settings.rs`，分别拥有所需缓存、取消登记和监听，不形成 C# 式的单体桥。
- `window/*` 由原生窗口在 UI 线程直接处理：`window/query`、`window/content-ready`、`window/drag`、`window/resize`、`window/minimize`、`window/maximize`、`window/close`。其余方法在工作线程执行，响应与事件排入队列后经窗口消息回到 UI 线程，再由 `PostWebMessageAsJson` 发回网页。
- 错误映射保持稳定：参数/状态校验回传应用中文提示；文件系统类失败回传统一可读说明；意外错误只回传内部错误类别，不泄漏原始异常或凭据。
- 路径参数先经工作区词法规范化与符号链接逐段解析校验；根路径边界比较防止同前缀兄弟目录绕过。
- 设置/会话读取按工作区门控：标签、活动文件、展开目录只属于 `LastWorkspace`；面板尺寸按 `ToolWindows.WorkspaceRoot` 归属，不跨工作区恢复。
- Git 写操作由处理器串行化并登记协作取消令牌；`write/cancel` 等待实际命令结束才应答。`git/fetch` 按 `requestId` 登记取消，`git/fetch-cancel` 只取消对应请求。进程取消通过 Job Object 结束子进程树，不伪造回滚结果。
- `git/status` 带约 300ms 短缓存，写操作、fetch、初始化和 `.git` 元数据事件使其失效；普通文件变化由 `WorkspaceFileWatcher` 推送，前端合并刷新。

## 4. 只读与预览安全

- 普通文档与冲突文件只读；Rust 桥不暴露保存、替换、写流或冲突结果写回能力。Markdown、JSON、换行与空白显示只在内存中生成。
- 文本读取在分配前检查大小：加载上限 20 MiB、只读预览前缀 2500 KiB、完整文本/Diff 侧 10 MiB、图片 25 MiB、像素上限 2500 万。文本支持 UTF-8（含 BOM）和带 BOM 的 UTF-16/32；无 BOM UTF-16 仅高置信度接受；非法 UTF-8 只显示摘要，不替换乱码。只有 `TextReady`/`TextPreview` 附带编码与换行信息。
- 支持 PNG、JPEG/JPG、BMP 预览；GIF、WebP 等按二进制摘要处理，不预览。
- 目录联接/符号链接不递归；工作区外普通文件符号链接仅允许本机固定磁盘上的只读目标；网络、远程、失效、循环目标拒绝。越界请求返回可读原因。
- Markdown/相对资源仍由前端工作区规则约束，不加载越界资源或原生 HTML；远程图片仅允许 HTTP/HTTPS 且只在用户打开预览时加载。
- JSON 严格解析、两空格缩进、保持键顺序、错误行列从 1 起按 Unicode 标量计数；`json/format` 输入上限 5 MB，不读写文件。

## 5. Git、搜索与外部进程

- Git 路径优先使用设置中的 `git.exe`，否则 `PATH`；最低 Git for Windows 2.40。Git 不可用与“不是 Git 仓库”区分；设置路径变化立即使解析缓存失效。每条命令以当前工作区为工作目录，继承系统凭据助手、SSH 与 hooks，不保存凭据。
- 文件提交走本机 Git：选中未跟踪文件先 `git add`，再 `git commit --only -- <paths>`；不建立自有索引事务。用户手工提交信息执行 Conventional Commits 兜底校验，仓库规则与 hooks 优先，不跳过 hooks。
- 历史使用 `--topo-order`，每页 100，分页与筛选在服务层完成；Diff 合并 HEAD 与磁盘最新内容、支持忽略空白/重命名/二进制摘要/双栏；超限只给摘要。回滚由本机 Git 恢复已跟踪文件，新增/未跟踪文件按勾选进入回收站或保留。
- 操作会话（merge/rebase/cherry-pick/revert）以真实 Git 元数据、未合并索引与工作区事实为准，不保存自造状态；Continue/Skip/Abort 只在真实可用时返回，取消后重新读取状态。
- 搜索调用随包 `tools/rg.exe`（否则 `PATH`），不建索引；文件名搜索始终遵循 `.gitignore`，全仓搜索默认遵循、可包含忽略文件，但 `.git` 永久排除。1001 条截断，15 秒超时与主动取消通过 Job Object 终止 rg 及子进程。
- 外部程序经 `ShellExecuteW`/资源管理器/终端适配启动；URI 仅允许 HTTP/HTTPS/mailto；工作区外路径拒绝。

## 6. 内置终端

- 按需通过 ConPTY 创建会话，默认 Windows PowerShell；允许 PowerShell 7、CMD、Git Bash、WSL 或用户自定义命令。配置失效明确报错，不静默换 shell。
- 每个标签独立会话，输出保留上限 4 MiB（UTF-16 码元，512 KiB 摊销余量），游标单调递增；单次读取默认 128 KiB，供前端轮询追平。当前实现由 Rust 会话内部缓存输出，替代 C# 的事件＋桥接缓冲。
- 每个会话使用独立 Job Object 与 `KILL_ON_JOB_CLOSE`；关闭时结束 shell 与子进程树，停止后可保留已缓冲输出用于最后一次读取。终端窗格与 xterm.js 交互由现有前端承载。

## 7. 性能、资源与验收口径

- 启动不扫描整棵目录、不读取全历史、不创建终端。文件树按展开目录枚举；历史分页；空闲不轮询仓库。再次打开同工作区通过共享映射激活既有窗口并退出新进程。
- 正式测量使用 Release `x86_64-pc-windows-msvc`、不连调试器；冷启动从进程创建到首次可操作渲染，内存按父进程关系归属到 Augit 主进程及其 WebView2 进程树，不能计入其他应用的 `msedgewebview2.exe`。
- 外部文件与本地 Git 变化目标 500ms 内反映；事件合并窗口为工作区 20ms、`.git` 50ms。未在当前机器完成 10 万文件/提交、Windows 10 22H2 实机或完整 500ms 统计验收的项目必须标注未验证。
- `--dpi 72..480`、`--pixel-exact` 与 `--width/--height` 保留作审计入口；正常启动跟随系统 DPI。

## 8. 本地数据与分发

- 设置、会话、最近目录、窗口与面板布局写入 `%LOCALAPPDATA%\Augit`，不向工作区写工具配置。`--settings-file` 与 `--user-data-folder` 仅用于隔离审计，要求绝对路径；隔离实例不参与用户单实例窗口复用。
- 设置损坏/截断/类型错误回退默认并在下次写入修复；主题仅 `System`/`Light`/`Dark`，界面字号 9–40，等宽正文固定 JetBrains Mono 13，界面字体固定 Microsoft YaHei UI 12 基准（旧外观只迁移一次）。
- 发布只提供便携 ZIP：`tools/release.ps1` 以锁定 `Cargo.lock` 构建，打包 `Augit.exe`、`web/`、`tools/rg.exe`、许可证与说明，`tools/audit/verify-rust-package.ps1` 校验清单/哈希/版本/无旧 .NET 产物，并可做真实启动关闭检查。
- 自动更新读取 Releases Atom，下载 `update.json`/签名，先 ECDSA P-256 验签再解析清单，校验包大小/SHA-256、安全解压、核对包内 `Augit.exe` 的 PE ProductVersion；应用内 `update/apply` 启动暂存的新版 `Augit.exe --apply-update`，由替换器等待旧 PID、备份、替换、失败回滚。当前真实整目录替换重启尚未做端到端实机验证。
- Windows 版本资源（图标、`ProductVersion`）由 `crates/augit-shell/build.rs` 通过 `embed-resource` 嵌入，发布脚本传入 `AUGIT_BUILD_VERSION`；版本缺失或与发布版本不一致时更新服务拒绝暂存包。

## 9. 当前迁移差异与验证

- **独立 Settings 与普通 Native Modal 子窗**：本轮未移植 C# 的 owned 子窗、共享业务控制器重挂、DWM 捕获与内存 PNG 背景合成。外壳不注入 `__augitNativeModalAvailable` / `__augitSettingsWindowAvailable`，前端按既有分支在主 WebView DOM 中呈现设置与模态；功能入口、只读边界与桥接能力保持可用，但原生窗口级闪帧/焦点/多屏行为不等同旧实现，不登记为已完成。
- **启动/设置预热**：未实现 C# 后期追加的独立设置预热队列；默认主窗、启动追踪、主题与恢复已验证。
- **其他差异**：终端不附加 `CREATE_NO_WINDOW`（当前 Windows 上附加会使 ConPTY 输出无数据）；自然排序的少数非 ASCII 区域权重与 .NET 当前区域设置存在差异；JSON 对未分配/私用区码点的转义与旧实现略有差异；更新 ZIP 解压使用系统 `tar.exe` 并做路径/类型预检。
- 测试、真实启动、截图与未验证项在 [Rust 重写说明](rust-rewrite.md) 与交付记录中持续登记，不用局部通过替代全量或跨平台验收。
