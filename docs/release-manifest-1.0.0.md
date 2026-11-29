# Augit 1.0.0 公开发布清单

本清单记录 `1.0.0` 正式版资产的构建方式、发布后核对结果和验证边界。Release 页面与 `SHA256SUMS.txt` 是资产哈希的权威来源；本文件在流水线完成后补入实际资产、构建提交和发布 id。

## 1. 发布身份

| 项 | 值 |
| --- | --- |
| 发布页 | <https://github.com/Paranoid49/Augit/releases/tag/v1.0.0> |
| Release id | `462321835` |
| Tag | `v1.0.0` |
| 构建方式 | GitHub Actions `.github/workflows/release.yml`，从 tag 指向的提交构建（run `46260474769`，2026-11-29） |
| 构建提交 | `c5acb7c11d60cd50bf7e97b37495bfffaeb92b9f` |
| 版本 | `1.0.0` |
| 形态 | **self-contained 便携 zip**（自带 .NET 10.0.11 Runtime） |
| 自动更新 | `update.json` + `update.json.sig`，ECDSA P-256 |
| 安装器 | **不提供**；发布单一便携 zip |
| FileVersion | `1.0.0.0` |
| 代码签名 | **NotSigned**（无 Authenticode；更新清单有独立签名） |

1.0.0 是把已通过实机升级验证的 `1.0.0-rc.18` 提升为正式版：运行代码不变，只更新版本号、发布文档和发布流水线（tag 推送不再默认标记 Pre-release）。正式版判定依据是用户于 2026-11-29 在 Windows 11 x64 与 Windows 10 22H2 x64 实机完成 `rc.17→rc.18` 公开自动升级后作出的发布决定；不是由 CI 或本文自动升级。

## 2. 资产

| 文件 | 大小 | SHA-256 |
| --- | ---: | --- |
| `Augit-1.0.0-win-x64-portable.zip` | 39,299,932 B | `d0d18269f45b7b51ac26606348852312b9edd294998efd333ba6c158730e2716` |
| `update.json` | 396 B | `4e91993c68697f610e0bfa7d7a544289937440b9f49216e4cbbbf7fa366a3698` |
| `update.json.sig` | 89 B | `6882a2160d4b927f9b2708c62c701659402fc4d5e1fbb24cf5446671552d45c1` |
| `SHA256SUMS.txt` | 259 B | `b41490fe3193df13f2c2af7257475e22526ee2ae3de8669f458e015637cb0506` |

## 3. 构建与验证

发布流水线执行标准 1.0.0 Release 构建、全部单元测试、便携打包、签名清单和发布上传。本机发布前门禁记录：

| 项 | 结果 |
| --- | --- |
| Release 构建 | **PASS**：0 警告 / 0 错误 |
| Core/Shell/Infrastructure 测试 | **PASS**：Core 77/77、Shell 286/286、Infrastructure 221/221，合计 584/584（排除 4 条 ConPTY，与 CI 口径一致）。首次门禁运行有 1 条 `FileSystemWatcher` 时序用例在负载下超时（656ms > 300ms），定向重跑 3/3 通过后整轮重跑通过；失败日志保留 |
| UI 资产 / 脚本编码 / 文档声明 / 覆盖率 / `dotnet format` / `git diff --check` | **PASS** |
| 本地 self-contained 便携包 | **PASS**：`39,299,929 B`，SHA-256 `6018c04d277710201eb55e0383fa6b43ee05df2fd99ca8aea0dad7cd4d45eb6a`；ProductVersion `1.0.0+3730182e…`、FileVersion `1.0.0.0`；窗口 296–306ms、首帧内容 2.39–2.85s、关闭 142.7–151.2ms、退出码 0、无残留；隐藏共享 .NET 启动 PASS |
| 首帧对照 | 同一环境复跑官方 rc.18 包首帧 2896.9ms（zip SHA-256 `f5f2a64c…` 与发布一致），说明首帧差异来自当前桌面会话，不是 1.0.0 回归 |
| 全量 live-shell | 历史 harness 仍有已知过期选择器；本版没有运行时代码变化，不以它冒充全绿 |

## 4. 自动更新

- rc.12 起内置签名自动更新；用户已确认 `rc.12→rc.13`、`rc.13→rc.14`、`rc.14→rc.15`、`rc.16→rc.17` 的公开升级路径完成。
- 用户于 2026-11-29 在 Windows 11 x64 与 Windows 10 22H2 x64 实机确认 `rc.17→rc.18` 公开升级完成。
- **`rc.18→1.0.0` 的公开升级端到端已由用户于 2026-11-29 在 Windows 11 x64 与 Windows 10 22H2 x64 实机确认完成**；`rc.15→rc.16` 仍未单独复验。`SemanticVersion` 已按 SemVer 2.0 判定 `1.0.0` 高于 `1.0.0-rc.18`；发布后匿名核对 Releases Atom 源包含 `v1.0.0` 条目，更新发现的发布源路径可用。
- 下载完整 zip 后校验签名、大小、SHA-256 和 `Augit.exe` ProductVersion；用户确认后由暂存的新版本执行替换，失败时回滚旧版本。
- 没有 Authenticode 代码签名，SmartScreen 仍可能提示未知发布者。

## 5. Windows 10 22H2 与用户确认

- 用户于 2026-11-28 确认在公司 Windows 10 22H2 实机连续运行多个 rc 版本，并确认 `rc.14 → rc.15`、`rc.16 → rc.17` 公开升级完成。
- 用户于 2026-11-29 确认同一台 Windows 10 22H2 实机与 Windows 11 实机均完成 `rc.17 → rc.18` 自动升级，并确认 1.0.0 官方包在这两台实机上的 `rc.18→1.0.0` 自动升级完成。官方 1.0.0 包已在 Windows 11 本机真实启动 PASS（窗口 298.9ms、退出码 0、无残留）。

## 6. 发布后核对

2026-11-29 已完成：

- 发布流水线 run `46260474769` 全部步骤 success；Release 页面标记为**正式版**（`prerelease=false`、`draft=false`，Release id `462321835`），四个资产匿名可下载；
- 匿名下载的 zip、`update.json`、`update.json.sig`、`SHA256SUMS.txt` 大小与 SHA-256 和发布正文一致，GitHub 资产 digest 与实测一致；
- `update.json` 使用内置公钥验签 **PASS**；清单版本、tag、资产名、大小、SHA-256 和 `notesUrl` 与本次发布一致；
- 官方便携包内容校验 **PASS**：必需文件、web 资源一致、无 PDB；`Augit.exe` 与三个托管程序集 ProductVersion `1.0.0+c5acb7c…`，FileVersion `1.0.0.0`；
- 官方便携包真实启动 **PASS**：窗口出现 298.9ms、首帧内容 2794.9ms、关闭 147.2ms、退出码 0、无残留子进程（首帧数值与同环境 rc.18 一致，见 §3 的对照）；
- `rc.18→1.0.0` 自动更新端到端：**PASS**，用户于 2026-11-29 在 Windows 11 x64 与 Windows 10 22H2 x64 实机确认完成；
- 全量 live-shell：**未通过**，原因是历史 harness 过期选择器；1.0.0 没有运行时代码变化，缺口保留。

状态：**PASS（正式资产、签名、官方启动与版本、rc.18→1.0.0 双平台实机升级）**；全量 live-shell 历史基线仍待复验，`rc.15→rc.16` 仍未单独复验。
