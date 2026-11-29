# Augit 1.0.0 发布说明

- 发布日期：2026-11-29
- 状态：**正式版（GitHub Release）**
- 构建方式：GitHub Actions 从 tag `v1.0.0` 构建；实际构建提交与资产哈希见[发布清单](release-manifest-1.0.0.md)
- 平台：Windows 10 22H2 x64、Windows 11 x64

## 1. 本版说明

Augit 1.0.0 是首个正式版本。相对 `1.0.0-rc.18`，运行代码没有变化：本版只更新版本号、发布文档和发布流水线（tag 推送时按版本后缀决定是否标记 Pre-release）。

用户于 2026-11-29 在 **Windows 11 x64** 与公司 **Windows 10 22H2 x64** 实机完成 `rc.17 → rc.18` 公开自动升级，并决定把该候选提升为正式 1.0.0。该结论来自真实日常使用，不是本仓库重新采集的逐帧/哈希日志。

1.0 的能力范围、已批准的范围差异和未验证项以 [README](../README.md)、[产品规格](product-spec.md) 和[已知限制](known-limitations-1.0.0.md)为准。Augit 不提供内置文本编辑和保存，不接入 AI，不提供 Force Push、子模块、平台接口或内置 Git Console。

## 2. 下载

| 文件 | 大小 | SHA-256 |
| --- | ---: | --- |
| [Augit-1.0.0-win-x64-portable.zip](https://github.com/Paranoid49/Augit/releases/download/v1.0.0/Augit-1.0.0-win-x64-portable.zip) | 39,299,932 B | `d0d18269f45b7b51ac26606348852312b9edd294998efd333ba6c158730e2716` |
| [update.json](https://github.com/Paranoid49/Augit/releases/download/v1.0.0/update.json) | 396 B | `4e91993c68697f610e0bfa7d7a544289937440b9f49216e4cbbbf7fa366a3698` |
| [update.json.sig](https://github.com/Paranoid49/Augit/releases/download/v1.0.0/update.json.sig) | 89 B | `6882a2160d4b927f9b2708c62c701659402fc4d5e1fbb24cf5446671552d45c1` |
| [SHA256SUMS.txt](https://github.com/Paranoid49/Augit/releases/download/v1.0.0/SHA256SUMS.txt) | 259 B | `b41490fe3193df13f2c2af7257475e22526ee2ae3de8669f458e015637cb0506` |

2026-11-29 通过匿名 GitHub 下载复核，GitHub 资产 digest 与 `SHA256SUMS.txt` 一致，`update.json` 使用内置公钥验签 **PASS**。

- **便携版**：自带 .NET 10.0.11 Runtime，不需要预装 .NET；只需系统已有 Microsoft Edge WebView2 Runtime。
- **自动更新资产**：`update.json` 和 `update.json.sig` 供应用检查更新使用；普通用户只需下载便携 zip。
- 设置和会话保存在 `%LOCALAPPDATA%\Augit`；替换程序目录不会丢失设置。
- Augit 自身未做 Authenticode 代码签名，SmartScreen 可能提示未知发布者；请用 `SHA256SUMS.txt` 核对下载完整性。更新清单另有独立 ECDSA 签名。

## 3. 验证摘要

- 发布前候选 `1.0.0-rc.18` 官方资产匿名核对 **PASS**：zip `39,299,514 B` / SHA-256 `f5f2a64c…`，`update.json` 使用内置公钥验签 **PASS**；官方包真实启动窗口 **283.2ms**、关闭 **131.9ms**、退出码 0、无残留子进程。
- `rc.17 → rc.18` 自动更新：用户于 2026-11-29 在 Windows 11 x64 与 Windows 10 22H2 x64 实机确认完成。
- `rc.18 → 1.0.0` 自动更新：用户于 2026-11-29 在 Windows 11 x64 与 Windows 10 22H2 x64 实机确认完成。
- 本机发布前门禁 **PASS**（2026-11-29）：Release 构建 0 警告 / 0 错误；Core **77/77**、Shell **286/286**、Infrastructure **221/221**，合计 **584/584**（排除 4 条 ConPTY 交互集成用例，与 CI 口径一致）；UI 资产一致性、脚本编码（34 个 `.ps1`）、文档声明、覆盖率、`dotnet format` 和 `git diff --check` 全部通过。首次门禁运行有 1 条 `FileSystemWatcher` 时序用例在负载下超时（656ms > 300ms），定向重跑 3/3 通过后整轮重跑通过；失败日志保留，不写成稳定通过。
- 本机 1.0.0 便携包 **PASS**：`39,299,929 B`，SHA-256 `6018c04d277710201eb55e0383fa6b43ee05df2fd99ca8aea0dad7cd4d45eb6a`；ProductVersion `1.0.0+3730182e…`、FileVersion `1.0.0.0`；窗口出现 **296–306ms**、首帧内容 **2.39–2.85s**、关闭 **142.7–151.2ms**、退出码 0、无残留；隐藏共享 .NET 后启动同样 PASS。
- 本机首帧内容样本高于 rc.18 早前记录的 555.8ms；同一环境复跑官方 rc.18 包为 **2896.9ms**，说明是当前桌面会话的 WebView2 首帧差异，不是 1.0.0 回归（本版无运行时代码变化）。启动 1 秒是持续目标，不作为本版发布门槛。
- 官方发布资产匿名核对 **PASS**：zip `39,299,932 B` / SHA-256 `d0d18269…`，版本 `1.0.0+c5acb7c…`；官方包真实启动窗口 **298.9ms**、首帧内容 **2794.9ms**、关闭 **147.2ms**、退出码 0、无残留；`update.json` 验签 **PASS**；Release 已标记为正式版（非 Pre-release，id `462321835`）。
- 全量 `live-shell` 仍受历史 harness 过期选择器影响，不作为全绿门禁；1.0.0 没有运行时代码变化，定向验证沿用 rc.18 结果。

## 4. 自动更新

- 支持签名自动更新（rc.12 起）：用户已确认 `rc.12→rc.13`、`rc.13→rc.14`、`rc.14→rc.15`、`rc.16→rc.17`，以及 2026-11-29 确认的 `rc.17→rc.18`。
- **`rc.18 → 1.0.0` 的公开升级端到端已由用户于 2026-11-29 在 Windows 11 x64 与 Windows 10 22H2 x64 实机确认完成**；`rc.15→rc.16` 仍未单独复验。语义化版本比较中 `1.0.0` 高于 `1.0.0-rc.18`；发布后匿名核对 Releases Atom 源包含 `v1.0.0`，更新发现的发布源路径可用。
- 启动后只后台检查一次；`File → Check for Updates…` 提供手动入口。
- 发现更新只显示通知；下载、校验签名/大小/SHA-256 和重启替换都需要用户操作，不静默升级。
- 便携目录必须可写；同一目录还有其它 Augit 窗口运行时更新会被拒绝。失败时保留或尝试恢复旧版本。
- 每次下载完整便携 zip（约 39 MB）；不做增量更新。
- 仍未做 Authenticode 签名；签名清单只保证更新来源和完整性，不代表 Windows SmartScreen 信任。

## 5. 平台与用户确认

- **Windows 11 x64**：完成主界面、便携包、屏幕阅读器和性能基线验证；2026-11-29 确认 `rc.17→rc.18` 与 `rc.18→1.0.0` 公开升级完成。
- **Windows 10 22H2 x64**：双显示器、100%/125%/150%/175%/200% 缩放、真实鼠标跨屏拖动、混合 DPI 启动、负坐标显示器布局、模拟显示器热插拔和深色窄窗已验证；用户于 2026-11-28 确认公司实机连续运行多个 rc 版本并完成 `rc.16→rc.17`，2026-11-29 确认 `rc.17→rc.18` 与 `rc.18→1.0.0` 升级完成。
- 干净虚拟机、真实缺少 WebView2、Narrator/JAWS/Braille、三块及以上显示器、物理拔插显示器和更多 DPI 组合仍按已知限制披露，不冒充通过。

## 6. 已知限制

完整清单见[已知限制](known-limitations-1.0.0.md)。重点：

- **未做 Authenticode 代码签名**，SmartScreen 可能提示未知发布者。
- WebView2 Runtime 仍是系统依赖；便携包不自动安装共享运行时，真实缺少 WebView2 的流程未实测。
- 自动更新需要可写的便携目录；断电/强杀更新器、磁盘满和杀毒软件拦截未完整复验。
- 80,000 行软换行会退回完整 DOM，首开可能数秒；屏幕阅读器离屏全文不能连续朗读。
- 500ms 外部刷新历史慢样本、Settings 冷开 567ms 样本仍未归因；像素整窗目标未整体达成，按持续改进登记。
- 分支切换等仅 Git 元数据变化而没有文件系统事件时，后台标签可能保留旧正文直到其路径再次变化或被选中。
- 已打开标签被外部删除时保留删除状态页，不自动关闭；这是已登记的产品差异。
- 不提供 Force Push、子模块、平台接口、Git Console 或遥测。

## 7. 反馈

通过 [GitHub Issues](https://github.com/Paranoid49/Augit/issues) 反馈。请附版本、复现步骤、期望/实际结果；异常退出时附 `%LOCALAPPDATA%\Augit\logs\augit.log` 末段，更新失败时附 `update.log` 末段（本机诊断日志，不上传；不包含文件内容或凭据）。
