# Rust 重写说明

2026-12-27 用户明确要求“用 rust 重写 augit”，本仓库从该指令起以 Rust 实现为唯一构建目标。产品范围、只读边界、视觉规范与网页桥接协议继续以[产品规格](product-spec.md)、[UX/UI 规格](ux-spec.md)、[统一设计系统](design-system.md)和现有 `web/` 前端为准。原 C# 实现保留在 `src/`、`tests/` 作为迁移对照，不参与 Rust 构建和发布。

## 1. 工作区划分

| crate | 职责 | 对应原 C# 模块 |
| --- | --- | --- |
| `crates/augit-core` | 不访问文件系统、进程或界面的纯规则：文档分类与编码、JSON 展示、工作区路径、自然排序、Git 模型与解析、搜索模型 | `Augit.Core` |
| `crates/augit-infrastructure` | 本机能力：只读文档读取、安全路径、目录与监听、ripgrep、设置存储、Win32 互操作、Git 进程与工作流、ConPTY、更新 | `Augit.Infrastructure` |
| `crates/augit-shell` | Win32 无边框窗口与 WebView2 宿主、命令行、主题、单实例、网页消息桥及处理器 | `Augit.Shell` |

`web/` 继续按源码原样由 WebView2 虚拟主机 `augit.local` 映射；HTML、CSS、JavaScript 与视觉稿共享资源保持字节一致，不引入前端构建链。主界面仍不接入 AI，不增加文本编辑、保存或冲突结果写回能力。

## 2. 消息桥

消息协议保持不变：

- 网页发送 `{ id, method, params }`。
- 外壳返回 `{ id, result }` 或 `{ id, error }`。
- 主动事件为 `{ event, payload }`，不带 `id`。
- `crates/augit-shell/src/bridge.rs` 负责请求解析、统一错误封装和处理器分发；各能力域在 `handlers/` 下独占实现，避免恢复 C# 单体桥接文件的耦合。
- `window/*` 窗口命令由原生窗口直接处理，其余方法进入消息桥工作线程，响应和事件经窗口消息回到 UI 线程后再交给 WebView2。

## 3. 前端与原生对话框

网页前端在未注入 `__augitNativeModalAvailable` / `__augitSettingsWindowAvailable` 时，会把既有模态和设置表单渲染在主 WebView 的 DOM 内。本轮 Rust 外壳利用该既有回退路径，优先交付可启动、可操作的主窗口、文件/Git/终端/设置桥接；C# 中独立 owned 设置窗口、共享业务控制器重挂、原生截图遮盖等窗口合成实现不在本轮移植范围。该差异会持续登记在验证记录中，不写成已完成独立原生模态。

## 4. 依赖登记

新增依赖必须锁定在 `Cargo.lock`，用途、运行时成本、替代方案、许可证和移除条件如下。运行时成本指便携包体积或进程常驻开销；纯 Rust 库不引入后台服务。

| 依赖 | 用途 | 运行时成本 / 替代方案 | 许可证 | 移除条件 |
| --- | --- | --- | --- | --- |
| `serde` / `serde_json` | 设置、Git 数据和网页桥 JSON 序列化 | 编译期与少量解析分配；替代为手写 JSON 会增加协议漂移风险 | MIT OR Apache-2.0 | 协议层整体替换为其他序列化格式时 |
| `windows` | 项目内最小 Win32/COM 声明，替代 C# P/Invoke | 仅编译所选 API；替代为手写 extern 声明成本高且易错 | MIT OR Apache-2.0 | 切换平台或平台层改用其他安全封装时 |
| `webview2-com` | 直接承载 WebView2（环境、控制器、消息、异步回调） | 不引入第二套 WebView2 运行时；替代为 C# 托管封装与 Rust 重写目标冲突 | MIT | 官方 Rust WebView2 绑定替换或界面技术栈再次变更时 |
| `notify` | 工作区与 `.git` 元数据事件监听 | 每实例一个文件系统观察线程；替代为轮询不符合“空闲不扫描”要求 | CC0-1.0 | Windows `ReadDirectoryChangesW` 封装成熟并替换时 |
| `regex` | Git 提交规范辅助校验与更新 XML 读取等文本规则 | 按需编译正则；替代为手写解析器收益有限 | MIT OR Apache-2.0 | 对应解析器改写为专用自动机时 |
| `chrono` | Git 时间解析与本地时间格式化 | 轻量日期库；替代为 Win32 时间 API 不具备跨测试可移植性 | MIT OR Apache-2.0 | Git 日期统一交给 `git log` 格式化后 |
| `base64` / `hex` / `sha2` / `p256` | 图片 data URL、更新包摘要与 ECDSA P-256 清单验签 | 仅在读取图片或更新时产生分配与计算；替代为 Win32 CNG 绑定增加 unsafe 面 | MIT OR Apache-2.0 | 更新验签改用系统 CNG 且已完成跨平台复核时 |
| `embed-resource`（仅构建） | 编译生成的 `.rc`，嵌入 Augit 图标与 PE `ProductVersion` | 仅构建时调用 Windows SDK `rc.exe`，不进入运行时；替代为手写 `.res` 或 `winresource` 同样依赖资源编译器 | MIT | 改用其他清单/资源嵌入方式或不再嵌入 Windows 版本资源时 |
| `tempfile`（仅测试） | 测试临时目录自动清理 | 不进入发布产物 | MIT OR Apache-2.0 | 测试改用受管临时目录工具时 |

## 5. 构建与验证

需要 Rust stable（最低 1.82）与 MSVC C++ Build Tools；WebView2 Runtime 仍是系统运行前提，Git 与 ripgrep 继续由系统/随包工具提供，不捆绑 Git。构建发布版：

```powershell
cargo test --workspace --locked
cargo build --release --locked -p augit-shell --bin Augit
powershell -NoProfile -File tools/release.ps1 -Version 1.1.0 -OutputDirectory artifacts\rust-1.1.0
```

CI 与本机验证记录见本节后续更新；未在实机验证的项目必须标注未验证。

### 5.1 已落地细节

- WebView2Loader 由 `webview2-com-sys` 在 MSVC 下静态链接，不再分发 `native/WebView2Loader.dll`。
- 资源脚本由 `crates/augit-shell/build.rs` 生成，版本取 `AUGIT_BUILD_VERSION`（发布脚本传入）或 Cargo 包版本，嵌入 `Augit.exe` 的 `ProductVersion` 与 `crates/augit-shell/resources/augit.ico`。
- 未实现独立 Settings/普通 Native Modal 子窗；前端自动使用既有 DOM 设置/模态回退。原 C# 的独立设置窗、控制器重挂、原生截图遮盖等合成路径保留为未移植项，不按“已对齐”登记。
- 外壳退出时在 `WM_DESTROY` 关闭 WebView2、释放单实例映射后结束进程；不再析构跨线程桥接对象，以避免桥接收尾线程拖住退出。

### 5.2 1.1.0 版本发布记录

- 2026-12-27 用户要求为 Rust 重写发布新的 `.1` 版本，正式版本号提升为 **1.1.0**：`Cargo.toml` 工作区版本、`Cargo.lock` 三个 Augit crate、`tools/release.ps1` 默认版本、PE `ProductVersion` 与 `docs/release-notes-1.1.0.md` 同步。
- 1.1.0 沿用 1.0.3 临时 Rust 构建的实现，不改变 `web/` 界面资源与产品桥接协议；发布包使用 `-Version 1.1.0 -OutputDirectory artifacts\rust-1.1.0` 生成，本地包大小与 SHA-256 见 `artifacts/rust-1.1.0/SHA256SUMS.txt` 与 `docs/release-notes-1.1.0.md`。
- 版本提升后的验证：Cargo 格式检查通过；`cargo test --workspace --locked --no-fail-fast` 与 Release 过滤 ConPTY 测试命令复跑通过（测试数量与 5.3 记录相同）；1.1.0 便携包经 `verify-rust-package.ps1 -ExpectedVersion 1.1.0` 校验文件清单、web 一致性、资产哈希、PE 版本 `1.1.0`，并真实启动出现窗口与 WebView2 子进程后以退出码 0 关闭。
- GitHub 远端发布未由本机执行：当前环境未登录 `gh`，发布流水线需在推送 `v1.1.0` 标签或手动触发后构建、生成签名更新清单并上传资产。本机提供的 `artifacts/rust-1.1.0` 是可直接运行和校验的正式版本包。

### 5.3 2026-12-27 初版验证记录（1.0.3 临时构建）

环境：Windows 11 家庭版中文版 x64，版本 `10.0.26300`，AMD Ryzen 7 8845HS，31.3 GiB 内存，Rust/Cargo `1.101.0`（`stable-x86_64-pc-windows-msvc`），Git `2.45.1.windows.1`。**Windows 10 22H2、32 位/ARM64、Windows Server、网络共享工作区与物理多显示器拔插未在本轮验证。**

自动化验证（2026-12-27，隔离 `CARGO_TARGET_DIR` 干净构建）：

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo test --workspace --locked --no-fail-fast` | **295 通过，0 失败，1 忽略**：`augit-core` 52（文档 29、文件 9、搜索 8、Git 核心 6）；`augit-infrastructure` 118 通过、1 忽略（单元 6；文档 11、文件 4、互操作 4、搜索 11、设置 11、监听 5；Git 17+6+10；ConPTY 3、终端核心 11；更新核心 9、更新服务 10）；`augit-shell` 125（库单测 73、workspace 桥 27、Git 桥 21、协议 4） |
| `cargo test --workspace --release --locked -- --skip terminal_conpty` | 通过（exit 0）：**292 通过，0 失败，1 忽略**，另有 3 个 ConPTY 实机用例按 CI 规则过滤；与 CI/发布流水线命令一致 |
| `updates_live_release_check_manual_smoke -- --ignored` | terminal-sys 已单独执行：真实联网读取 Releases Atom、验签、下载 39,309,712 字节、SHA-256 校验与 `tar.exe` 解压均通过；默认全量测试忽略此联网冒烟 |
| `cargo clippy --workspace --all-targets --locked` | 可编译；仍有若干风格类警告（未启用 `-D warnings` 门禁），不影响测试与发布 |
| `tools/audit/verify-ui-assets.ps1` | PASS，11 个共享资源与视觉稿一致 |
| `tools/audit/verify-script-encoding.ps1` | PASS，36 个 `.ps1` 满足 BOM/ASCII 规则 |
| `node tools/audit/check-doc-claims.cjs`、`node tools/audit/coverage-generator.test.cjs` | 通过 |

真实外壳与前端联动（占位测试目录，测试后清理）：

- 启动 `Augit.exe --workspace <仓库> --web-root web --theme light --open docs/rust-rewrite.md --no-session-restore`，CDP 读取真实 DOM：URL 含 `theme=light`，`html.dataset.theme=light`、`body` 背景 `rgb(233, 234, 238)`、`window.__augitErrors=[]`、`__augitReady=true`、`__augitGitReady=true`；Project 树 70 个可见树项，Git Log 载入 100 条提交，`document/read` 返回 `TextReady` 并以 Markdown 渲染。
- 点击标题栏 Settings 入口，DOM 回退正常打开设置；选择 Dark 并 Apply 后前端 `body.dataset.theme=dark`，隔离 `settings.json` 写入 `"theme":"Dark"`，`settings/read` 返回 `"Dark"`。
- 点击工具轨 Terminal，xterm 与 ConPTY 会话建立，显示真实 `Windows PowerShell 5.1` 提示符 `PS D:\github\Augit>`，无未捕获异常。
- `WM_CLOSE` 后窗口消失、WebView2 与终端子进程回收，主进程约 60–80ms 内退出；隔离便携包检查记录 `exitCode=0`。
- 发布包 `artifacts/rust-1.0.3/Augit-1.0.3-win-x64-portable.zip`（5,144,755 字节，SHA-256 `0dbc7f64fc411d1e37519b77aa8399a03eee9f97640409bc49fba1e2869f3a81`）经 `verify-rust-package.ps1` 校验：文件清单完整、打包 `web/` 与仓库逐文件一致、锁定运行时资产哈希一致、无 PDB/旧 .NET 产物、`Augit.exe` ProductVersion `1.0.3`，真实启动出现窗口/WebView2 子进程并干净退出（exit code 0）。最终哈希以 `artifacts/rust-1.0.3/SHA256SUMS.txt` 为准。

未完成/未验证：独立原生 Settings/模态子窗、更新器真实整目录替换重启、真实 HTTP/SSH 远端认证与凭据脱敏端到端、Windows 10 实机、10 万文件/提交规模与完整 500ms/内存统计验收。不得把本记录写成完整产品发布验收。
