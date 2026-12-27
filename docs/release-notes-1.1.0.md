# Augit 1.1.0 发布说明

- 发布日期：2026-12-27
- 版本类型：正式版
- 版本主题：Rust 重写后的首个正式版本
- 构建方式：Rust stable（MSVC x64）Cargo Release 构建；`v1.1.0` 标签流水线负责公开资产、更新清单签名与上传。
- 目标平台：Windows 10 22H2 x64、Windows 11 x64；本机实际验证环境为 Windows 11 x64（build 26300），Windows 10 未在本轮实机验证。

## 重写

- 原生 Win32 外壳与 WebView2 宿主改由 Rust 实现，便携包不再依赖 .NET 或 Visual C++ Redistributable，也无需随包分发 `WebView2Loader.dll`。
- 领域规则、只读文档与预览、安全路径、文件监听、ripgrep 搜索、设置持久化、Git 读写与操作会话、ConPTY 终端、自动更新验签与网页消息桥均已迁移为 Rust；`web/` 界面资源与视觉稿保持字节一致。
- 继续沿用原产品边界：不接入 AI，不提供内置文本编辑、保存或冲突结果写回；普通文件与 Diff 只读；Git 操作只通过本机 Git 执行。
- `Augit.exe` 嵌入 Augit 图标与 Windows `ProductVersion`，版本资源为 `1.1.0`。

## 验证

- 格式检查通过；debug 全量测试 295 通过、0 失败、1 个手动联网更新冒烟忽略。
- Release 同款 CI 命令（过滤 3 个需要交互式控制台的 ConPTY 用例）292 通过、0 失败、1 忽略。
- 真实外壳验证 Markdown 文档读取与预览、Project 树、Git Log、Settings 写入隔离设置文件、ConPTY PowerShell 终端与窗口关闭回收；便携包通过内容、共享资源、运行时资产、版本与真实启动/退出校验。
- 完整验证记录见 `docs/rust-rewrite.md`；本地构建的便携包校验和以 `artifacts/rust-1.1.0/SHA256SUMS.txt` 为准，流水线重新构建后以对应 Release 的 `SHA256SUMS.txt` 为准。

## 已知限制

- 独立原生 Settings 与普通 Native Modal 子窗尚未移植，界面使用主 WebView DOM 中的设置/模态回退；旧 C# 的独立设置窗、控制器重挂与原生截图遮盖合成路径不在 1.1.0 范围。
- 自动更新已实现清单验签、下载、安全解压、版本核对与替换器，但真实整目录替换重启尚未完成端到端实机验证。
- 尚未完成 Windows 10 22H2 实机、32 位/ARM64、Windows Server、网络共享、物理多显示器拔插与 10 万文件/提交规模验收。
- 可执行文件未做 Authenticode 代码签名；更新清单由发布流水线使用独立 ECDSA P-256 密钥签名。

## 下载

<!-- RELEASE_ASSETS -->

仅提供 Windows x64 自包含便携包，不需安装器或 .NET；系统需已有 Microsoft Edge WebView2 Runtime。Rust 版不携带 .NET Runtime，不写入系统 PATH，也不修改共享运行时。已有 1.0.x 用户可通过应用内检查更新或手动下载 1.1.0 便携包；升级前请关闭所有 Augit 窗口。
