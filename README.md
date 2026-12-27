# Augit

[![CI](https://github.com/Paranoid49/Augit/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Paranoid49/Augit/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Paranoid49/Augit?label=release)](https://github.com/Paranoid49/Augit/releases/tag/v1.1.0)

Augit 是面向「代码由外部 AI、脚本或人工修改」这一协作方式的轻量 Windows 只读项目查看器与 Git 图形工具。开发者在 Augit 中浏览项目、检查变化并执行 Git 操作；Augit 不接入 AI，也不提供普通代码编辑和保存。

本源码对应 **Augit 1.1.0 正式版**：这是 Augit 完成 Rust 重写后的首个版本。原生 Win32 外壳、文档与搜索、Git、ConPTY 终端、设置/更新和消息桥均由 Rust 实现（`crates/augit-core`、`crates/augit-infrastructure`、`crates/augit-shell`）；界面仍由 `web/` 的 HTML/CSS/JS 与系统 WebView2 承载，只读边界、产品能力与网页消息协议保持既有行为。版本变更见 [1.1.0 发布说明](docs/release-notes-1.1.0.md) 与 [CHANGELOG.md](CHANGELOG.md)。

原 C# 1.0.3 实现保留在 `src/`、`tests/` 作为迁移对照，不再参与构建与发布。Rust 版的验证范围、依赖登记与尚未移植的原生窗口合成差异见 [Rust 重写说明](docs/rust-rewrite.md)。

## 下载与运行（无需从源码构建）

| 方式 | 下载 | 适合场景 |
| --- | --- | --- |
| 便携版 | [Augit-1.1.0-win-x64-portable.zip](https://github.com/Paranoid49/Augit/releases/download/v1.1.0/Augit-1.1.0-win-x64-portable.zip) | 解压即用；不需要管理员权限、.NET 或 VC++ 运行库；大小与哈希见发布页及校验和 |
| 校验和 | [SHA256SUMS.txt](https://github.com/Paranoid49/Augit/releases/download/v1.1.0/SHA256SUMS.txt) | 下载后核对文件完整性 |

发布页：<https://github.com/Paranoid49/Augit/releases/tag/v1.1.0>

变更记录：<https://github.com/Paranoid49/Augit/blob/main/CHANGELOG.md>
自动更新与签名说明：[docs/auto-update.md](https://github.com/Paranoid49/Augit/blob/main/docs/auto-update.md)

- 只发布自包含便携 zip，不提供安装器；解压后直接运行 `Augit.exe`。
- 1.1.0 Rust 便携包不依赖 .NET 或 Visual C++ Redistributable，不写系统 PATH、不添加资源管理器菜单，也不会安装或修改共享运行时；仅 WebView2 Runtime 需要系统已有。
- 设置和会话保存在 `%LOCALAPPDATA%\Augit`；替换程序目录不会丢失设置。
- 支持应用内自动更新：下载并校验签名清单后，由用户确认重启替换；不静默升级。
- **未做代码签名**：Augit 可执行文件没有 Augit 自身 Authenticode 签名，Windows SmartScreen 可能提示「未知发布者」。更新清单另有独立 ECDSA 签名；如不放心，请先核对 `SHA256SUMS.txt`。

## 系统要求

- Windows 10 22H2 x64 或 Windows 11 x64。不支持 32 位、ARM64、Windows Server、Windows 预览版、网络共享目录和远程文件系统。
- **Rust 构建的便携版（1.1.0）**：自带静态链接的 C 运行库，不需要 .NET 或 Visual C++ Redistributable；只需系统已有 Microsoft Edge WebView2 Runtime。历史 1.0.3 官方包仍自带 .NET 10 Runtime。
- Microsoft Edge WebView2 Runtime（Evergreen）。主界面本身由 WebView2 承载，缺少时无法加载界面。
- 使用 Git 功能时需要 Git for Windows 2.40 或更高版本。Augit 不捆绑 Git，优先使用设置中指定的 `git.exe`，否则使用系统 `PATH` 中的 Git。

## 验证状态

### 1.1.0 Rust 重写版（2026-12-27）

- **Windows 11 x64（build 26300）**：本机干净构建的 debug 全量测试 295 通过、0 失败、1 个联网冒烟忽略；Release 测试（过滤 3 个托管 CI 无交互控制台的 ConPTY 用例）292 通过、0 失败、1 忽略。真实外壳验证了 Markdown 文档读取与预览、Project 树、Git Log、Settings 写盘、ConPTY PowerShell 终端、窗口关闭回收，便携包真实启动/关闭与内容校验 PASS。原始记录见 [Rust 重写说明](docs/rust-rewrite.md)。
- **尚未验证**：Windows 10 22H2 实机、独立原生 Settings/模态子窗（当前使用 DOM 回退）、自动更新的真实整目录替换重启、Windows 多显示器物理拔插、10 万文件/提交与完整性能/内存验收。
- 1.1.0 本地便携包与校验和由 `tools/release.ps1 -Version 1.1.0` 生成；正式发布资产以对应 GitHub Release 与 `SHA256SUMS.txt` 为准。

### 历史 1.0.x C# 版本记录

以下记录属于 C# 实现的历史 1.0.x 版本，不代表 1.1.0 Rust 版的实机验证范围；未验证项不写成已通过：

- **Windows 11 x64**：主界面、便携包、屏幕阅读器与性能基线；2026-11-29 确认 `rc.17→rc.18` 与 `rc.18→1.0.0` 公开升级完成。
- **Windows 10 22H2 x64（`10.0.19045.6456`）**：双显示器、真实鼠标跨屏拖动、混合 DPI 启动、100%/125%/150%/175%/200% 缩放、负坐标显示器布局、模拟显示器热插拔和深色窄窗已验证。用户于 2026-11-28 确认在公司 Windows 10 22H2 实机连续运行多个 rc 版本，并完成 `rc.16→rc.17` 公开升级；2026-11-29 确认同一实机 `rc.17→rc.18` 与 `rc.18→1.0.0` 公开升级均完成。验证记录见 [`docs/win10-22h2-multimonitor-dpi-fixes-2026-10-26.md`](https://github.com/Paranoid49/Augit/blob/main/docs/win10-22h2-multimonitor-dpi-fixes-2026-10-26.md)。
- 本次公开 1.0.0 资产由 GitHub Actions 从 `v1.0.0` 标签构建，运行代码与 rc.18 相同；2026-10-25 的旧 rc.2 冻结构建从未公开上传，其原始哈希无法复核。本 Release 中的资产与 `SHA256SUMS.txt` 是发布基准。
- rc.10 的终端重做已在 Windows 11 x64 实机验证多标签、Shell 菜单、设置热切换和关闭确认；实际 Release 便携包真实启动 PASS（窗口出现 380.7ms、关闭 104.8ms、退出码 0、无残留子进程），隐藏共享 .NET 后启动 PASS（窗口出现 501.6ms、关闭 100ms）；全新 Windows 虚拟机仍待复验。
- rc.11 修复终端 Shell 菜单灰底、+ 默认新建、Settings 预热速度和关闭确认像素；Windows 11 x64 实测连续打开 Settings 为 102–485ms，极早点击最坏 661ms，主窗首窗约 367ms。实际 Release 便携包真实启动 PASS（窗口出现 463ms、关闭 128.6ms、退出码 0、无残留子进程），隐藏共享 .NET 后启动 PASS（窗口出现 451.1ms、关闭 127.1ms）。
- rc.12 修复选中终端标签高亮、Settings 默认终端不再关闭已打开终端、移除无功能 Tab Options、固定 UI 字体，并加入签名自动更新；本机 569/569 测试通过。实际 Release 便携包真实启动 PASS（窗口出现 482.1ms、关闭 111.1ms、退出码 0、无残留子进程），隐藏共享 .NET 后启动 PASS（窗口出现 468.2ms、关闭 111.6ms）；本机以同源 rc.11 测试构建从公开 Release 自动更新到 rc.12 PASS。
- rc.13 修复 SQL/未知扩展名 UTF-16 文本被误判为二进制，加入进程内 JSON 临时格式化窗口、右下角通知关闭叉、启动时记录 Recent Workspaces 和双击 Shift 文件搜索；本机 581/581 测试通过。实际 Release 资产已匿名复核：便携包 `39,282,490 B`、SHA-256 `23534777…`，签名/内容 PASS；官方包窗口与主界面启动 PASS；公开 rc.12 到 rc.13 自动更新替换 PASS。详见[rc.13 发布清单](https://github.com/Paranoid49/Augit/blob/main/docs/release-manifest-1.0.0-rc.13.md)。

- rc.14 加入 `File → Check for Updates…` 手动更新检查，并修复原生模态窗口打开/关闭的透明闪烁与方角外框；覆盖 Format JSON、New Branch 及所有同类模态。本机 582/582 测试通过。实际 Release 资产已匿名复核：便携包 `39,284,414 B`、SHA-256 `55a241cc…`，签名/内容 PASS；官方包主界面启动 PASS；公开 rc.13 到 rc.14 自动更新替换 PASS。详见[rc.14 发布清单](https://github.com/Paranoid49/Augit/blob/main/docs/release-manifest-1.0.0-rc.14.md)。
- rc.15 修复打开 Format JSON 等原生模态窗口时主界面整块闪黑、关闭时约 160ms 旧表单淡出；Git 回滚对话框按 IDEA `RollbackChangesDialog` 重做为 `Rollback Changes` 多文件勾选树；打开另一个工作区不再恢复旧仓库标签，已不存在的文件不再变成「文件已被删除、重命名或替换」的幽灵标签，同名文件也不会错误显示旧仓库内容。本机 582/582 测试通过。实际 Release 资产已匿名复核：便携包 `39,292,879 B`、SHA-256 `dd507c3c…`，签名/内容与官方包启动 PASS；用户后续确认 rc.14 → rc.15 自动更新端到端完成。详见[rc.15 发布清单](https://github.com/Paranoid49/Augit/blob/main/docs/release-manifest-1.0.0-rc.15.md)。
- rc.16 修复更新检查受 GitHub API 限流、Changes 工具栏 Rollback/Show Diff 启用条件、Rollback Changes 对话框空 included 状态、关闭原生模态后的前台恢复，并新增右键 `Copy Path/Reference…` 绝对路径复制；本机 Release 单元测试 584/584，定向 live-shell 54/54。验证与资产见[rc.16 发布清单](https://github.com/Paranoid49/Augit/blob/main/docs/release-manifest-1.0.0-rc.16.md)。
- rc.17 修复项目树、Changes 和 Git 日志右键未选中行时旧高亮不更新：右键先替换高亮、焦点和状态路径，再打开目标菜单；Changes 右键不额外刷新 Diff，Git 日志同步提交详情。本机 Release 单元测试 584/584，定向 live-shell 3/3；用户于公司 Windows 10 22H2 实机确认 rc.16→rc.17 公开升级完成。
- rc.18 修复 Rollback Changes 树展开箭头被全局绝对定位拉到对话框左侧、不随目录层级缩进的问题；箭头恢复行内 flex 布局并与复选框/目录图标对齐。本机 Release 单元测试 584/584，Rollback 定向 live-shell 19/19；用户于 2026-11-29 确认 `rc.17→rc.18` 在 Windows 11 x64 与 Windows 10 22H2 x64 实机升级完成。
- 1.0.0 运行代码与 rc.18 相同，只更新版本号、发布文档和发布流水线；发布前门禁、本地 1.0.0 便携包与官方资产复核结果见[1.0.0 发布清单](https://github.com/Paranoid49/Augit/blob/main/docs/release-manifest-1.0.0.md)。

仍未验证：干净虚拟机运行、真实缺少 WebView2 的流程、三块及以上显示器、物理拔插显示器、更多 DPI 组合、Narrator/JAWS/Braille 完整会话，以及更长期的真实日常使用观察。

## 便携版：解压即用

- 把 `Augit-1.1.0-win-x64-portable.zip` 解压到任意本地目录，运行其中的 `Augit.exe`。
- 1.1.0 Rust 便携版静态链接 C 运行库，新电脑无需预装 .NET 或 Visual C++ Redistributable；不写入系统 PATH，不添加资源管理器菜单，也不会安装或修改共享运行时。
- 首次启动没有可用最近目录时显示「Open Workspace」启动页，不会把 `Augit.exe` 所在的发布目录当成项目；请通过「打开目录」选择真实工作区。
- 仍需系统已有 Microsoft Edge WebView2 Runtime。缺少 WebView2 时 Augit 会明确提示缺失项，并给出微软官方下载入口；补齐后重新运行即可。
- 设置保存在 `%LOCALAPPDATA%\Augit`；不会向被浏览的仓库写入工具配置。

## 打开目录

- 在界面中选择「打开目录」或「最近目录」。
- 命令行可用 `Augit.exe .` 或 `Augit.exe <目录>` 打开指定目录；需要全局 `augit` 命令时由用户自行把便携目录加入 `PATH`。
- 不自动添加资源管理器右键菜单；需要时由用户自行创建快捷方式。

同一目录只保留一个 Augit 窗口；再次打开同一目录时会激活已有窗口并退出新进程。

## 只读边界

- 普通文件、Markdown、JSON、Diff、提交历史和 Blame 均为只读；Augit 不提供内置文本编辑和保存。
- 冲突文件同样只提供冲突状态、文件列表和普通只读 Diff。冲突文本由用户已有的外部编辑器或终端修改；Augit 在外部处理完成后同步状态，并提供 Continue / Skip / Abort。
- 文本文件上限 10 MB；超过上限不读取正文，只显示文件信息并允许用系统默认程序打开。
- 文本 Diff 仅在两侧内容都不超过 10 MB 且生成的 Diff 不超过 20 MB 时展示完整正文；超过上限时只显示文件状态和两侧大小。
- 图片预览只支持 PNG、JPEG/JPG 和 BMP，不支持 GIF、WebP。Markdown 预览不渲染原生 HTML。
- 不提供 Force Push、Git 子模块、GitHub/GitLab 平台接口、内置 Git Console、多 Changelist、代码补全、调试器、插件市场或 AI 集成。
- 不做遥测、崩溃上报，不启动常驻服务；启动后会向 GitHub Releases 检查一次更新，可在没有网络时静默跳过；只有用户主动执行 Git 操作时，才由本机 Git 修改工作区。

## Git 与认证

- 所有 Git 命令都以当前工作区为执行目录，使用该仓库自己的 `.git`、仓库配置、hooks、凭据和 SSH 环境。
- 认证交给 Git Credential Manager、SSH agent 或终端中已有的登录方式。Augit 不保存、不读取明文凭据，也不会在错误信息中输出凭据。
- Push 保留并显示目标 URL；支持非快进失败后由用户外部解决并重试，但不会代替用户强制推送。

## 已知限制

以下限制与 1.1.0 的实际验证状态一致；历史 1.0.x 条目保留用于说明现有前端与产品的已知边界，未验证项不写成已通过。

- **Rust 重写当前边界**：独立原生 Settings/普通模态子窗尚未移植，前端使用 DOM 内设置/模态回退；自动更新的真实整目录替换重启未做端到端验证；Rust 版当前只在 Windows 11 x64（build 26300）实机验证，Windows 10 22H2 未验证。详细记录见 [Rust 重写说明](docs/rust-rewrite.md)。
- **未做 Authenticode 代码签名**：Augit 可执行文件没有 Augit 自身代码签名，Windows SmartScreen 可能显示未知发布者提示；自动更新清单使用独立的 ECDSA 签名。
- **干净虚拟机与真实缺少 WebView2 的流程未实测**：便携包真实启动已验证，但真实缺少 WebView2 的机器和干净虚拟机没有条件复验。
- **三块及以上显示器、物理拔插显示器未验证**：双显示器、负坐标和软件模拟热插拔已通过；三屏与物理拔线已由用户移出本次验收范围。
- **无障碍**：大文本编辑区向辅助技术暴露虚拟化列表（文件总数、绝对行号、活动行与键盘可达），但离屏全文不会同时存在于可访问树中，连续全文朗读仍受虚拟化限制。真实 NVDA 会话和纯 OS 键盘导航已覆盖小文件、2,001 行与 80,001 行抽样。
- **500 毫秒状态同步**：普通文件外部修改与本地 Git 状态刷新按 500 毫秒目标验证；后续 20/20 轮为 236–293ms，但历史 611/552/624ms 慢样本未完成归因，不能写成已稳定达标。
- **Settings 冷开**：3 次全新进程为 491/451/567ms，未连续达成 500ms；500ms 超时与异常路径已有受控单测，2904ms 历史慢样本未复现。
- **超大文本开启软换行**：80,000 行/约 3MB 文件会退回全量行 DOM，页面级构建 3.62–9.78s，真实外壳首测 5.23s；之后滚动、查找、跳转、全选与关闭可用。大文件建议保持软换行关闭。
- **真实鼠标 Continue Rebase 仅覆盖代表性场景**：两文件 rebase 冲突、外部删除一个并编辑暂存另一个后，真实前台 OS 鼠标点击已通过；Skip/Abort、反向解决顺序和二进制冲突未用真实鼠标复验。
- **像素目标未整体达成**：共享功能页与 PyCharm 2026.2.1 的整窗像素对照仍有未通过页面，按持续改进登记，不冒充通过。
- **视觉范围差异**：不提供参考的右侧 42 CSS 工具轨，Settings 为简化自定义结构，终端为简洁 xterm；这些是已批准的范围差异，不是待修复缺陷。
- **Windows 10 22H2**：用户于 2026-11-28 确认在公司 22H2 实机连续运行多个 rc 版本，并完成 `rc.16→rc.17` 公开升级；2026-11-29 确认 `rc.17→rc.18` 与 `rc.18→1.0.0` 升级完成。若仍异常退出，请附 `%LOCALAPPDATA%\Augit\logs\augit.log` 末段或 Windows 应用程序日志中的崩溃事件。
- **真实日常使用观察仍在继续**：1.0.0 已发布，仍需真实仓库中的长期使用反馈；Augit 不做遥测，问题请通过 Issue 反馈。

## 从源码构建

需要 Rust stable（最低 1.82）、MSVC C++ Build Tools 与 Windows SDK；执行 cargo 的终端需已进入 x64 MSVC 开发者环境。Rust 版不需要 .NET SDK。

```powershell
cargo test --workspace --locked
cargo build --release --locked -p augit-shell --bin Augit
powershell -NoProfile -File .\tools\release.ps1 -Version 1.1.0 -OutputDirectory artifacts\rust-1.1.0
powershell -NoProfile -File .\tools\audit\verify-rust-package.ps1 `
  -PortableZip artifacts\rust-1.1.0\Augit-1.1.0-win-x64-portable.zip `
  -OutDir artifacts\rust-verify-1.1.0 -ExpectedVersion 1.1.0 -SkipLaunch
```

发布脚本执行锁定依赖的 Release 构建，把 `Augit.exe`、`web/`、随包 `tools/rg.exe`、许可证和说明文档打包为 win-x64 便携 zip，校验文件清单、哈希、无 PDB 与无旧 .NET 产物后清理暂存目录。原 `dotnet` 构建脚本与 `Augit.slnx` 只服务 C# 迁移对照。

发布与 CI 流程见 [`docs/releasing.md`](https://github.com/Paranoid49/Augit/blob/main/docs/releasing.md)。

## 项目结构

- `crates/augit-core`：Rust 领域模型与纯逻辑（文档分类、JSON、Git 模型与补丁解析、路径规则、搜索模型）。
- `crates/augit-infrastructure`：Rust 本机能力（文档/目录、设置、Git、ripgrep、Win32 互操作、ConPTY、更新）。
- `crates/augit-shell`：Rust 原生 Win32 外壳 + WebView2 宿主、消息桥与各能力域处理器。
- `src/`、`tests/`：原 C# 实现与测试，仅作迁移对照，不参与 Rust 构建。
- `web`：界面资源（HTML/CSS/JS），与 `docs/ux-mockups` 共用同一套样式与场景脚本。
- `docs`：产品规格、架构、UX/设计规范、验收证据与各专项记录。
- `tools`：发布脚本、更新签名、真实像素采集和界面审计工具。
- `.github/workflows`：Windows CI 与发布流水线。

## 反馈

通过 [GitHub Issues](https://github.com/Paranoid49/Augit/issues) 反馈。请附上版本（`Augit.exe` 文件属性或更新提示）、复现步骤、期望结果和实际结果，必要时附截图。若异常退出，请附 `%LOCALAPPDATA%\Augit\logs\augit.log` 末段（本机诊断日志，不上传；不包含文件内容或凭据）。Augit 不做遥测和崩溃上报，不会自动上传代码、日志或使用数据。

## 许可证

本项目以 [MIT 许可证](LICENSE) 发布。第三方依赖的用途、成本、许可证与移除条件见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)；分发包内同时包含各依赖的许可证原文。
