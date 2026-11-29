# Augit 1.0.0-rc.18 公开发布清单

本清单记录 `1.0.0-rc.18` 公开预发布资产的构建方式、发布后核对结果和验证边界。Release 页面与 `SHA256SUMS.txt` 是资产哈希的权威来源；本文件在流水线完成后补入实际资产、构建提交和发布 id。

## 1. 发布身份

| 项 | 值 |
| --- | --- |
| 发布页 | <https://github.com/Paranoid49/Augit/releases/tag/v1.0.0-rc.18> |
| Release id | `462310476` |
| Tag | `v1.0.0-rc.18` |
| 构建方式 | GitHub Actions `.github/workflows/release.yml`，从 tag 指向的提交构建（run `46258759645`，2026-11-29） |
| 构建提交 | `9721c33d4c7107bb6d12e2796c108d19ffcf42e1` |
| 版本 | `1.0.0-rc.18` |
| 形态 | **self-contained 便携 zip**（自带 .NET 10.0.11 Runtime） |
| 自动更新 | `update.json` + `update.json.sig`，ECDSA P-256 |
| 安装器 | **不提供**；发布单一便携 zip |
| FileVersion | `1.0.0.0` |
| 代码签名 | **NotSigned**（无 Authenticode；更新清单有独立签名） |

rc.18 修复 Rollback Changes 树展开箭头被全局绝对定位拉到对话框左边、不随目录层级缩进的问题。

## 2. 资产

| 文件 | 大小 | SHA-256 |
| --- | ---: | --- |
| `Augit-1.0.0-rc.18-win-x64-portable.zip` | 39,299,514 B | `f5f2a64c071cc548d013e82ef3514d7bfd805f862ce10892ac4dbaa9ca8f1340` |
| `update.json` | 432 B | `9cbd5eaa8f7ba24996ab31dd130309fb1765a2078e3c9e42a10f772ff84e127b` |
| `update.json.sig` | 89 B | `fce291553cede27bdeeb0943a31664191342d0c075478a7c093247b4029f199a` |
| `SHA256SUMS.txt` | 265 B | `1a74fe5024baab2bfcf43048301f8fcf762f7941620830176502af64ff6e20e9` |

## 3. 构建与验证

发布流水线执行标准 rc.18 Release 构建、全部单元测试、便携打包、签名清单和发布上传。本机发布前门禁记录：

| 项 | 结果 |
| --- | --- |
| Release 构建 | **PASS**：0 警告 / 0 错误 |
| Core/Shell/Infrastructure 测试 | **PASS**：Core 77/77、Shell 286/286、Infrastructure 221/221，合计 584/584（排除 4 条 ConPTY，与 CI 口径一致） |
| UI 资产 / 脚本编码 / 文档声明 / `dotnet format` / `git diff --check` | **PASS** |
| Rollback 箭头定向 live-shell | **19/19 PASS**：根/目录箭头 computed `position:static`，目录箭头按深度缩进且在行内 |
| 本地 self-contained 便携包 | **PASS**：`39,299,511 B`，SHA-256 `ec0d99cb10eed89cd0c32f2d8db0a5b7fca6fd5c4abbc992775d5c4bf73eb7a6`；ProductVersion `1.0.0-rc.18+d35b27b…`；窗口 287.2ms、首帧 595.9ms、关闭 132ms、退出码 0、无残留 |
| 全量 live-shell | 历史 harness 仍有已知过期选择器；本版不以它冒充全绿 |

## 4. 自动更新

- rc.12 起内置签名自动更新；用户已确认 `rc.12→rc.13`、`rc.13→rc.14`、`rc.14→rc.15`、`rc.16→rc.17` 的公开升级路径完成。
- **`rc.17→rc.18` 的公开升级端到端在发布后验证**；`rc.15→rc.16` 仍未单独复验。
- 下载完整 zip 后校验签名、大小、SHA-256 和 `Augit.exe` ProductVersion；用户确认后由暂存的新版本执行替换，失败时回滚旧版本。
- 没有 Authenticode 代码签名，SmartScreen 仍可能提示未知发布者。

## 5. Windows 10 22H2 与用户确认

- 用户于 2026-11-28 确认在公司 Windows 10 22H2 实机连续运行多个 rc 版本，并确认 `rc.14 → rc.15`、`rc.16 → rc.17` 公开升级完成。
- rc.18 启动与升级仍待用户在公司实机复验；不把 Windows 11 结果写成新包已在 Windows 10 验证。

## 6. 发布后核对

2026-11-29 已完成：

- 发布流水线 run `46258759645` 全部步骤 success；Release 页面标记为 **Pre-release**（id `462310476`），四个资产匿名可下载；
- 匿名下载的 zip、`update.json`、`update.json.sig`、`SHA256SUMS.txt` 大小与 SHA-256 和发布正文一致；
- `update.json` 使用内置公钥验签 **PASS**；
- 官方便携包内容校验 **PASS**：必需文件、web 资源一致、无 PDB；`Augit.exe` 与三个托管程序集 ProductVersion `1.0.0-rc.18+9721c33…`，FileVersion `1.0.0.0`；
- 官方便携包真实启动 **PASS**：窗口出现 283.2ms、首帧 555.8ms、关闭 131.9ms、退出码 0、无残留子进程；
- `rc.17→rc.18` 自动更新端到端：**本机未完成**（公开旧包在本机正常入口启动时旧版 WebView2 环境未建立，未进入更新界面）；仍需用户/可正常启动旧包的机器复验；
- 全量 live-shell：**未通过**，原因是历史 harness 过期选择器；rc.18 Rollback 箭头定向块 19/19 通过，缺口保留。

状态：**PASS（预发布资产、官方启动与签名）**；`rc.17→rc.18` 公开升级和全量 live-shell 历史基线仍待复验。
