# Changelog

本文件记录用户可见的发布变化。版本号遵循 SemVer；`1.0.0` 是首个正式版本。

## [Unreleased]

## [1.1.0] - 2026-12-27

### Changed

- 用 Rust 重写原生 Win32 外壳、WebView2 宿主、领域规则、文件/搜索/设置、Git 引擎、ConPTY 终端、自动更新与网页消息桥；`web/` 界面资源与只读产品边界保持不变。Rust 便携包不再依赖 .NET 或 Visual C++ Redistributable，并静态链接 WebView2Loader。
- `Augit.exe` 嵌入应用图标与 Windows `ProductVersion` 资源；发布脚本、CI、日常启动脚本与架构/验证文档同步迁移至 Cargo 与 Rust。

### Verification

- debug 全量测试 295 通过、0 失败、1 忽略；Release（CI 过滤 ConPTY 实机用例）292 通过、0 失败、1 忽略。
- 真实外壳完成文档预览、Project/Git Log、Settings 写盘、ConPTY 终端与关闭回收验证；1.1.0 便携包完成内容一致性与真实启动/退出校验。

### Known limitations

- 独立原生 Settings/普通 Modal 子窗本轮使用 DOM 回退；自动更新真实整目录替换重启、Windows 10 22H2 实机与完整大仓库性能验收待后续验证。详见 `docs/release-notes-1.1.0.md` 与 `docs/rust-rewrite.md`。

## [1.0.3] - 2026-12-25

### Fixed

- 工具窗口标题的横线按钮现在始终隐藏所在区域，不再受正文焦点或当前活动工具归属影响：Project、Commit、Git 日志、文件历史、分支比较与 Terminal 共用同一隐藏语义，再次点击工具轨恢复原工具类型。隐藏终端不结束会话，文件历史隐藏仍按既有规则释放预览正文。
- 移除 Project、Commit、Git 日志、文件历史与 JSON 工具栏中没有实际动作的三点占位；保留 Terminal 的 More Actions 菜单与历史筛选/工具溢出入口，主窗口最小化保持独立。
- 发布门禁中的文档计数恢复自洽：更新过期的 PowerShell 脚本数量与 `check()` 调用点登记值。

## [1.0.0] - 2026-11-29

首个正式版本。运行代码与 `1.0.0-rc.18` 相同，只更新版本号、发布文档和发布流水线。

### Changed

- 版本号由 `1.0.0-rc.18` 提升为 `1.0.0`；发布流水线在推送 tag 时按版本是否带预发布后缀决定 GitHub Release 还是 Pre-release，正式版本不再被默认标记为预发布。
- 已知限制、验证边界与正式版判定依据见 `docs/known-limitations-1.0.0.md` 和 `docs/release-manifest-1.0.0.md`。

## [1.0.0-rc.18] - 2026-11-29

### Fixed

- Rollback Changes 树的所有展开箭头不再被全局绝对定位拉到对话框最左侧叠成一列；目录/文件箭头随深度留在各自行内，和复选框、目录图标与名称对齐。

## [1.0.0-rc.17] - 2026-11-28

### Fixed

- 项目树、Changes 和 Git 日志的右键菜单现在先选中被右键的行再打开：未选中行的高亮、键盘焦点、菜单动作目标与选中状态一致；右键已选中行保持当前选择。Changes 右键不会因此额外打开或刷新 Diff，Git 日志会同步提交详情。

## [1.0.0-rc.16] - 2026-11-28

### Added

- 项目树和 Commit 改动列表的右键菜单新增 `Copy Path/Reference…` 二级菜单：`Absolute Path` 复制当前工作区绝对路径，`Path from Content Root` 保留原有项目内相对路径复制；支持悬停/`ArrowRight` 展开、`Esc` 逐级收起、右缘自动向左翻，复制失败仍显示原因与未改变状态。参考 PyCharm 2026.2.1 与 `intellij-community` 的 `CopyFileReference` 组。

### Fixed

- 检查更新改为读取 GitHub Releases Atom 源，不再匿名调用有 60 次/小时配额限制的 GitHub REST API，避免公司 NAT/VPN 或其他工具耗尽配额后出现 `403 (rate limit exceeded)`；发布源不可达、限流和超时改为可读说明，不再直接显示 .NET HttpClient 的原始英文错误。
- Commit 工具窗的 Rollback 不再错误要求先选中文件行：非模态提交模式下存在改动即可用，无行选中时以已勾选文件为目标；Show Diff 在无行选中时回退到首个已勾选文件，两者都没有时才禁用并说明原因。
- Rollback Changes 对话框无行选中且无 included 文件时从空勾选开始，`Rollback` 与 Diff/预览按钮禁用，不再默认勾选整棵树冒充用户选择；根节点显示工作区名，底栏按钮恢复 30px 紧凑高度，工具条分隔与禁用状态按 IDEA 对齐。
- 关闭原生模态窗口时先恢复所有者窗口启用与前台再隐藏子窗，避免主界面短暂掉到其它应用后面或闪烁一下才回来；嵌套模态退出共用同一顺序。

## [1.0.0-rc.15] - 2026-11-26

### Fixed

- 打开 Format JSON、New Branch、Push、Reset、Stash、Worktree、远端管理、Rollback 等所有原生模态窗口时，主界面不再整块闪黑；背景快照在首图就绪前不再以全尺寸透明表面参与合成，业务 WebView2 在背景首帧屏障完成后才移出主窗口。
- 关闭上述原生模态窗口时，旧对话框不再以约 160ms 的半透明淡出叠在主界面上；模态窗口按产品规格即时消失，不再播放系统整窗隐藏过渡。
- 打开另一个工作区时不再按相对路径恢复上一个工作区的标签：已不存在的 `global.json` 等文件不再变成显示「文件已被删除、重命名或替换」的幽灵标签，同名文件也不会错误显示旧仓库内容。同一工作区恢复时跳过已不存在的文件并激活首个仍存在的标签；显式打开不存在的文件只在右下提示区说明原因，文件外部变化时后台已打开标签也会重新读取。

### Changed

- Git 回滚对话框按 IDEA `RollbackChangesDialog` 整改为 `Rollback Changes` 多文件勾选树：按目录分组、根/目录半选、状态计数、`Delete local copies of added files`、Rollback/Close；新增/未跟踪文件在未勾选删除副本时保留本地文件。所有 Changes 工具栏和右键入口共用，不再显示旧版单文件红色警告+比较视图。

## [1.0.0-rc.14] - 2026-11-19

### Fixed

- 原生模态窗口打开/关闭时不再出现透明快照闪烁；窗口四角按共享 CSS 圆角裁切，不再显示套在圆角外的系统方角边框。覆盖 Format JSON、New Branch 及其他同类模态窗口。

### Added

- `File → Check for Updates…` 手动更新检查：明确显示正在检查、发现新版本、已是最新或检查失败原因；隔离实例和网络/代理问题不再静默。

## [1.0.0-rc.13] - 2026-11-18

### Added

- `View → Format JSON…` 和 `Ctrl+Shift+J` 打开进程内 JSON 临时格式化窗口；粘贴文本后查看/复制格式化结果，关闭窗口后本次进程内保留，重启清空，不创建或写入文件。
- 双击 `Shift` 与 `Ctrl+P` 一样打开快速文件搜索。

### Fixed

- 右下角通知增加可点击的关闭叉；外部打开失败等错误通知不再只能等下一次状态变化。
- 启动时记录最近打开的工作区（去重置顶、最多 10 个）；「Open Workspace」的 Recent Workspaces 不再持续为空。
- SQL 等未知扩展名的 UTF-16 文本（含带 BOM 和可确认的无 BOM 内容）改为按只读文本预览；此前含 NUL 的 UTF-16 文件被误判为二进制。文本换行、编码显示和截断均按实际编码处理。

## [1.0.0-rc.12] - 2026-11-06

### Fixed

- 终端多标签只有当前标签显示浅灰圆角卡片和边框，未选中标签恢复透明；此前所有标签同底，当前会话无法辨认。
- 删除编辑标签区右侧无功能的 Tab Options 三点按钮；Markdown 的原文/对照/预览三模式按钮仍保留在右侧。
- Settings 的界面字体固定为 Microsoft YaHei UI，不再提供字体下拉；界面字号仍可自由调整，系统缺字体时静默回退到 Segoe UI。
- 修改 Settings 默认终端不再关闭或重启已经打开的终端；已有标签保持原 Shell，只有之后点击 + 新建的标签使用新配置。

### Added

- 便携版内置自动更新：启动后检查签名 `update.json`，下载完整便携 zip，校验 ECDSA 签名、大小与 SHA-256，用户确认后重启替换；失败自动回滚旧版本。
- Release 资产改为单一 self-contained 便携 zip，附 `update.json`、`update.json.sig` 和 `SHA256SUMS.txt`；不再构建或发布安装器。

## [1.0.0-rc.11] - 2026-11-02

### Fixed

- 终端 Shell 菜单改用标准菜单项锚点，去掉浏览器按钮默认的灰色块背景。`+` 现在按 Settings 中的默认 Shell 直接新建标签，只有 `⌄` 打开 Shell 选择菜单。
- Settings 在 WebView2 环境就绪后立即并行预热，并在点击发生在预热中时直接呈现已构建页面；关闭后立即重新预热，减少首次/快速重开设置时落到冷启动路径。
- 终端关闭确认按 IntelliJ `MessageDialog` 实机校正：390×202、内容与标题同左缘、无标题分隔线、圆角警告三角、32px 圆角按钮。

## [1.0.0-rc.10] - 2026-10-29

### Added

- 终端工具窗支持同时打开多个标签：标题栏显示 `Terminal | Local × + ⌄`，标签可切换、单独关闭；`+`/`⌄` 直接列出 Windows PowerShell、PowerShell 7、Command Prompt、Git Bash、Ubuntu（WSL）和 Settings，不必先打开设置。
- 终端标签标题栏保留当前 Shell 的 title/aria 信息；关闭全部标签后才收起工具窗，隐藏工具窗时后台会话继续保留。

### Changed

- 修改 Settings → Terminal 的 Shell 或自定义命令后即时应用到空闲的默认终端会话，不需要重启应用；用户已经输入过命令的会话不会被静默终止，新建终端会使用新配置。
- 关闭仍有前台进程的终端改用 JetBrains 风格的 `Process 'Terminal Local (N)' Is Running` 警告：橙色警告三角、`Don't ask again`、`Terminate` / `Cancel`；无前台进程时仍直接关闭。

### Fixed

- 修复切换 Terminal Shell 后终端无法打开、改回旧 Shell 也无法恢复、必须重启应用的问题：每个标签使用独立 ConPTY 会话，启动失败或设置变化时释放旧会话后再启动，不再复用卡死的单会话状态。
- 终端标签使用稳定的 `Local` / `Local (2)` 编号；关闭后新建不会留下无限增长的 `Local (N)` 或切换错标签。
- 标题栏三条杠菜单与品牌徽标垂直对齐：菜单条按标题栏 30px 控件高度居中，File/View/Git 不再被 `data-typography-preview` 旧规则挤到第二行；动作弹层固定在标题栏底边下方。
- 普通对话框标题栏的 × 恢复关闭：Open Workspace、Create Git Repository、Smart Checkout、工作树/Stash 管理等未自定义关闭状态机的对话框点击 × 会关闭覆盖层；Push/Clone/Stash/Reset/Rollback/Remote 仍走自己的清理与运行中保护。
- 主窗口标题改为工作区目录名（如 `ops-server-report-resend`），Windows 任务栏悬停缩略图和 Alt-Tab 不再把所有项目都标成 `Augit`；欢迎页仍为 `Augit`，设置窗口为 `Settings`。
- 设置窗口在后台静默预热：主窗加载完成后预先构建隐藏设置页，点击齿轮直接显示，实测点击到呈现约 **124ms**（冷启动路径仍保留兜底）；关闭后重新预热，连续打开不再每次等待 WebView2 冷启动。

## [1.0.0-rc.9] - 2026-10-29

### Added

- 新增 Augit 自有蓝底白 A 徽标：标题栏、工作区 chip、对话框标题使用同一 SVG；exe/任务栏/Alt-Tab/安装器/网页 favicon 使用同一图形。

### Changed

- 正文行号栏按 PyCharm 复原：行号左对齐、右侧竖线、行号栏使用编辑区底色（深色主题不再用工具面板底色），正文与竖线之间留出间距，代码末尾保留 12px 底部留白。
- 标题栏三条杠菜单按 PyCharm 复原：点击后隐藏三条杠，只显示 File/View/Git；Settings 收进 File；hover 入口自动切换下拉，指针离开标题栏/菜单区域后整体恢复；动作菜单绝对定位在对应入口下方，不再落到窗口底部；移除顶层 Terminal。
- 点击左上角项目名改为 PyCharm 风格的项目下拉：不再打开单独的 Open Workspace 窗口；菜单提供 Open Workspace…、Clone Repository…、当前项目及 Recent Projects，点击外部/Esc 关闭。

### Fixed

- 非模态弹层支持点击外部关闭：全局搜索、项目树/引用/提交右键菜单、Git 分支筛选、分支弹层、标题栏主菜单和原生 `<details>` 下拉都在点击弹层外后关闭；若指针下就是按钮、树行、标签或链接，关闭后这次点击继续触发该控件；只有不可交互区域才只关闭。模态对话框保持原有遮罩/取消行为。

## [1.0.0-rc.8] - 2026-10-27

### Changed

- 按 PyCharm 2026.2 实机重做分支弹层：`Recent`/`Local`/`Remote`/`Tags` 默认折叠，`Local` 按 `/` 建目录子树，upstream 只放 tooltip，弹层固定宽度/最大高度并滚动。
- 分支弹层搜索实时过滤并自动展开命中分组；无命中显示 `No matching branches`；顶部动作补回 `Ctrl+T`/`Ctrl+K`/`Ctrl+Shift+K`/`Ctrl+Alt+N` 快捷键提示。
- 分支行不再显示行尾 chevron/upstream 长文本；完整 PyCharm `NextStep` 行内二级菜单仍未实现，行动作走右键/菜单键/Shift+F10。

### Fixed

- 长分支列表不再把弹层拉成一整屏；弹层树区独立滚动。
- 保留 rc.7 欢迎页单窗口、分支树折叠、欢迎页不轮询 changes，以及 rc.6 的选择目录缓冲区/`--workspace` 修复。

## [1.0.0-rc.7] - 2026-10-27

### Fixed

- **首次打开出现两个窗口**：从欢迎页成功启动/激活目标项目后关闭欢迎窗口；目标窗口成为唯一项目窗口。
- **分支列表无法折叠**：全局恢复 `[hidden] { display: none !important; }`，修复 `.tree-row { display:flex }` 覆盖 `hidden` 导致折叠/搜索过滤只改属性、行仍可见的问题；`Local`、`codex` 等分组现在真正隐藏。
- **分支弹层右侧动作面板无条件出现**：移除 `liveBranchesPopover()` 中常驻的“当前分支动作”面板；默认只显示分支/标签列表，行动作仍通过右键/菜单键/Shift+F10 打开。
- **欢迎页 `workspace/changes` 超时 toast**：欢迎空目录不再启动 changes 轮询，也不读取 Git 状态/历史/引用。

### Changed

- 行尾 chevron 暂只作视觉提示，完整行内二级菜单未实现；在已知限制中登记。
- 其余 rc.6 修复保持不变：`SHBrowseForFolder` 输出缓冲区、`--workspace` 新窗口参数、CETCompat、async void 边界、本地日志。

## [1.0.0-rc.6] - 2026-10-26

### Fixed

- **选择目录后 `comctl32.dll` 崩溃**：`BROWSEINFO.pszDisplayName` 从 `string.Empty` 改为显式非托管 `MAX_PATH` 缓冲区；`SHBrowseForFolder` 不再向不可变字符串写入，避免 `c0000005` 在用户确认目录后终止进程。
- **选择目录后新窗口报 `ArgumentException (0x80070057)`**：`CreateAugitWorkspaceStartInfo` 显式传 `--workspace <path>`；`ShellOptions.Parse` 同时支持 `augit <目录>` 位置参数，修复启动器与解析器契约不一致。
- 新增启动器/解析器集成测试，直接解析 `ArgumentList` 验证工作区路径；更新启动器参数契约测试。
- 保留 rc.5 的首次启动/旧 LastWorkspace 欢迎页、CETCompat、async void 边界、本地日志与 `git init` 超时。

### Changed

- 测试总数 Shell **271**、Infrastructure **207**；Windows 11 上真实“欢迎页 → Choose Directory → 目标目录”流程已复验，Win10 22H2 实机仍待复验。

## [1.0.0-rc.5] - 2026-10-26

### Fixed

- 首次启动工作区判定覆盖旧版本保存的 `LastWorkspace`：如果最近目录等于程序目录或 `%LOCALAPPDATA%\Augit\Welcome`，仍显示「Open Workspace」欢迎页，不再恢复发布目录并自动弹出「Create Git Repository」。
- 无需用户手动删除 `%LOCALAPPDATA%\Augit\settings.json` 即可从 rc.3/rc.4 的旧设置升级。

### Changed

- 其余 rc.4 修复保持不变：`CETCompat=false`、async void 异常边界、本地 `augit.log`、`git init` 30 秒超时与本地路径校验；便携版 self-contained、安装版 framework-dependent。
- 新增“旧 LastWorkspace 等于程序目录”测试；Windows 10 22H2 启动路径仍待用户实机复验。

## [1.0.0-rc.4] - 2026-10-26

### Fixed

- Windows 10 22H2 首次启动选择目录后卡住/退出的加固：apphost 显式 `CETCompat=false`；首次启动在程序目录时改用欢迎空目录并显示「Open Workspace」，不再把发布目录当项目或自动弹出「Create Git Repository」。
- `OnWebMessageReceived`/`OnNavigationCompleted` 增加 async void 异常边界，处理器异常只写本地日志，不再终止进程。
- 新增 `%LOCALAPPDATA%\Augit\logs\augit.log` 本地诊断日志（启动、桥接异常、watcher 初始化异常、WebView2 进程失败），不上传、不记录文件内容/Git 输出/凭据，4 MB 轮换。
- `git/init` 增加 30 秒超时和本地固定磁盘路径校验，避免在网络/异常目录上无限停在 “Initializing…”。
- 保留 rc.3 的 self-contained 便携版（.NET 10.0.11），安装版仍为 framework-dependent 联网安装器。

### Changed

- 新增首次启动回退与显式写超时测试；测试总数 Shell 270、Infrastructure 207。
- rc.4 的 Windows 10 22H2 启动路径修复仍待在用户出问题的实机复验；rc.2/rc.3 的 Win10 界面/DPI/安装证据不覆盖本版启动路径。

### Known limitations

完整列表见 [`docs/known-limitations-1.0.0-rc.4.md`](docs/known-limitations-1.0.0-rc.4.md)。重点：Win10 22H2 修复待复验、干净虚拟机/真实缺 WebView2、三屏/物理拔线、80,000 行软换行、离屏全文连续朗读、Settings 冷开 567ms、500ms 历史慢样本未归因、整窗像素目标未整体达成。

## [1.0.0-rc.3] - 2026-10-26

### Fixed

- 便携版改为 **self-contained**，自带 .NET 10 Runtime；没有预装 .NET 的新电脑不再先弹出 .NET 宿主错误，解压后可直接运行 `Augit.exe`。
- 发布脚本分别构建 framework-dependent 安装版和 self-contained 便携版，并拒绝两种运行时形态混装。
- self-contained 还原使用独立的 `packages.selfcontained.lock.json` 与 `--locked-mode`，不改写主 `packages.lock.json`。
- 本机在隐藏/失效共享 .NET 路径后验证便携包真实启动：窗口正常、退出码 0、无残留子进程。

### Changed

- README、架构 §7、运行时依赖说明、发布流程和已知限制同步为“便携版 self-contained、安装版联网安装器”；安装版的 .NET 检测/下载逻辑保持不变。
- 安装版仍是小型联网安装器；便携版仍要求系统已有 WebView2，但不安装或修改共享运行时。
- rc.2 的公开 Release 保留，不覆盖、不改写；rc.3 运行代码与 rc.2 相同。

### Known limitations

完整列表见 [`docs/known-limitations-1.0.0-rc.3.md`](docs/known-limitations-1.0.0-rc.3.md)。重点：干净虚拟机/真实缺 WebView2、三屏/物理拔线、80,000 行软换行、离屏全文连续朗读、Settings 冷开 567ms、500ms 历史慢样本未归因、整窗像素目标未整体达成。

## [1.0.0-rc.2] - 2026-10-26

### Added

- 公开 GitHub 预发布（Pre-release），提供 Windows x64 安装器、便携 zip 和 `SHA256SUMS.txt`，真实用户无需从源码构建。
- Windows CI（`.github/workflows/ci.yml`）与手动发布流水线（`.github/workflows/release.yml`）。
- 发布清单、发布流程、Issue 反馈模板和 `CHANGELOG.md`。
- Windows 10 22H2 多显示器与混合 DPI 验证：100%/125%/150%/175%/200%、负坐标布局、模拟热插拔、深色窄窗。
- 安装器在缺少 .NET 10 的 Windows 10 22H2 实机上完成确认、下载、校验与安装的验证记录。

### Fixed

- 真实鼠标跨屏拖动后窗口逻辑尺寸不再缩小；`WM_DPICHANGED` 按旧/新 DPI 保持逻辑视口。
- 混合 DPI 启动按目标显示器自己的 DPI 解释保存位置，不再放大或回退到主屏默认位置。
- Settings 子窗改用 Owner 当前显示器 DPI，修复 175% 下内容被压缩。
- 200% + 1024×640 窄窗时 Settings 与主窗不再压住任务栏，底部按钮保持可见。
- 大文本活动行向屏幕阅读器暴露行号与正文，不再只播报位置。
- 首次打包启动时 WebView2 探测早于加载器加载导致的启动回归。
- 缺少运行时时在窗口出现前给出缺失项、微软官方地址和便携说明。
- `0.1.0 → 1.0.0-rc.2` 覆盖升级、PATH 恢复、设置保留和卸载清理。

### Changed

- README 改写为面向真实用户的下载、安装、便携、验证状态和已知限制说明；增加 CI/Release 徽章。
- 默认分支与公开发布对齐到 `1.0.0-rc.2`；历史 `8643b9e` 冻结构建从未公开上传，公开资产由当前源码重建并在发布清单记录哈希。
- 发布流水线从 tag 构建并生成带实际哈希的 Release 正文；托管 CI 排除需要交互式控制台的 ConPTY 用例，并为 FileSystemWatcher 设置显式的 runner 预算，本地/真实桌面仍保留 500ms 产品断言。
- 发布说明明确：这是预发布候选，不是正式 1.0；Augit 仍未代码签名。

### Known limitations

完整列表见 [`docs/known-limitations-1.0.0-rc.2.md`](docs/known-limitations-1.0.0-rc.2.md)。重点：80,000 行软换行全量 DOM、屏幕阅读器离屏全文连续朗读、Settings 冷开 567ms、500ms 历史慢样本未归因、整窗像素目标未整体达成、干净虚拟机/真实缺 WebView2 未验证。
