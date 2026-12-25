# Augit 1.0.3 公开发布清单

本清单记录 `1.0.3` 正式版资产的构建方式、发布后核对结果和验证边界。Release 页面与 `SHA256SUMS.txt` 是资产哈希的权威来源；本文件在流水线完成后补入实际资产、构建提交和发布 id。

## 1. 发布身份

| 项 | 值 |
| --- | --- |
| 发布页 | <https://github.com/Paranoid49/Augit/releases/tag/v1.0.3> |
| Release id | `497280379` |
| Tag | `v1.0.3` |
| 构建方式 | GitHub Actions `.github/workflows/release.yml`，从 tag 指向的提交构建（run `51781420449`，2026-12-25） |
| 构建提交 | `9fd6633d06e9f1aa418e2e85f8cd7f7415ec6dac` |
| 版本 | `1.0.3` |
| 形态 | **self-contained 便携 zip**（自带 .NET 10.0.11 Runtime） |
| 自动更新 | `update.json` + `update.json.sig`，ECDSA P-256 |
| 安装器 | **不提供**；发布单一便携 zip |
| FileVersion | `1.0.3.0` |
| 代码签名 | **NotSigned**（无 Authenticode；更新清单有独立签名） |

1.0.3 修复工具窗口标题动作：Project、Commit、Git 日志、文件历史、分支比较与 Terminal 的横线按钮始终隐藏所在区域，再次点击工具轨恢复原工具；移除标题与 JSON 工具栏中没有实际动作的三点占位。同一提交也包含发布门禁文档计数的过期值修正。

## 2. 资产

| 文件 | 大小 | SHA-256 |
| --- | ---: | --- |
| `Augit-1.0.3-win-x64-portable.zip` | 39,309,712 B | `8ff4fb9f1c631255a8e8f83765d9b7de532db8d4aa25a630ece046ff0a58d4e2` |
| `update.json` | 396 B | `c1e6782dea2f0c0ce2faee91bfb7a07a3d93a1fc208613b942d929b6f0f3412a` |
| `update.json.sig` | 89 B | `1da0613809b1db5adce701eaae67f48a090e6d37e49d9d33704571ca2e40468f` |
| `SHA256SUMS.txt` | 259 B | `59ab256b1d3ea1c9824784913fee7e451af73ab166d22ed0b6265317f1e110be` |

## 3. 构建与验证

发布流水线 run `51781420449` 全部步骤 success；同一提交的 CI run `51781405357` success。本机发布前门禁记录（2026-12-25）：

| 项 | 结果 |
| --- | --- |
| Release 构建 | **PASS**：0 警告 / 0 错误 |
| Release 测试（本机全量） | **PASS**：Core 77/77、Shell 288/288、Infrastructure 225/225，合计 590/590 |
| 定向 Node 测试 | **PASS**：标题动作 82/82；Project 定位、改动渲染、状态区范围 46/46 |
| 真实 WebView2 标题动作 | **PASS**：Project、Commit、Git 日志、文件历史、分支比较、Terminal 六类工具的隐藏与恢复全部通过；正文与终端会话保持，`deadMore=0`，真实 More Actions 菜单可用；进程正常退出且无残留、临时目录已删除。使用本地 Release 外壳与当前网页，系统 10.0.26300 |
| 框架按钮矩阵 | **PASS**：24/24（`tools/verify-ux-frame-buttons.cjs`，含主题、字号、缩放与终端加载状态） |
| UI 资产 / 脚本编码 / 文档声明 / 覆盖率生成器 / `git diff --check` | **PASS** |
| 本地 self-contained 便携包 | **PASS**：`tools/release.ps1 -Version 1.0.3` 打包成功，`verify-portable-package.ps1 -SkipLaunch` PASS；本地字节不代表公开资产 |

本轮未运行全量 `live-shell`，也未重新完成 Windows 10、正式 Windows 11 版本矩阵、深色及混合 DPI 验证；不把它写成通过。`tools/verify-ux-history-toolbar.cjs` 仍因旧的中文菜单断言未通过，本版未为迁就该断言修改产品行为。既有已知限制不因本版发布而视为解决。

## 4. 发布后核对

2026-12-25 已完成：

- 发布流水线全部步骤 success；Release 页面标记为**正式版**（`draft=false`、`prerelease=false`，Release id `497280379`），四个资产匿名可下载；`/releases/latest` 重定向到 `v1.0.3`，正文包含发布说明与由本次资产生成的 SHA-256 表。
- 匿名下载的 zip、`update.json`、`update.json.sig`、`SHA256SUMS.txt` 的大小与 SHA-256 均和 `SHA256SUMS.txt`、Release API 的资产 digest 一致。
- `update.json` 使用内置公钥验签 **PASS**（PowerShell 7；Windows PowerShell 5.1 的 `ECDsaCng` 不支持 `ImportSubjectPublicKeyInfo`，不能用于该脚本）。清单的 `version`、`tag`、资产名、`size`、`sha256` 与 zip 一致，`notesUrl` 指向本次 Release。
- 官方便携包内容校验 **PASS**：必需文件齐全、web 资源与仓库一致、无 PDB；`Augit.exe` 与三个托管程序集的 ProductVersion 均为 `1.0.3+9fd6633d06e9f1aa418e2e85f8cd7f7415ec6dac`，FileVersion 为 `1.0.3.0`。本次公开资产使用 `-SkipLaunch` 校验内容与版本，未重新做公开包真实启动；本地 Release 外壳的真实 WebView2 验证见 §3。
- `1.0.1→1.0.2`、`1.0.2→1.0.3` 的自动更新端到端未在本轮实机复验；不把下载、验签和内容校验写成升级成功。

状态：**PASS（正式资产、签名、内容与版本、本地 Release 真实 WebView2 定向验证）**；自动更新端到端升级与 Windows 10 / 正式 Windows 11 全平台矩阵未在本轮复验。
