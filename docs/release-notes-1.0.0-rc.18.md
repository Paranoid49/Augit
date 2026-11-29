# Augit 1.0.0-rc.18 发布说明

- 发布日期：2026-11-29
- 状态：**公开预发布候选（GitHub Pre-release）**，不是正式 1.0
- 构建方式：GitHub Actions 从 tag `v1.0.0-rc.18` 构建；实际构建提交与资产哈希见[发布清单](release-manifest-1.0.0-rc.18.md)
- 平台：Windows 10 22H2 x64、Windows 11 x64

## 1. 本版变化

rc.18 修正 Rollback Changes 树的展开箭头布局：

- **箭头回到各自行内**：此前全局 `.change-chevron { position:absolute; left:0 }` 也作用到 Rollback 树，所有深度的箭头都被拉到对话框最左侧叠成一列，复选框/目录图标/名称却继续缩进。
- 现在绝对定位只保留给 Changes 分组头；Rollback 根、目录和文件行按层级缩进，箭头与复选框、目录图标和名称对齐，文件行保留箭头占位宽度。
- rc.17 的项目树/Changes/Git 日志右键先选中、rc.16 的更新检查/回滚对话框/模态前台恢复等能力继续保留。

## 2. 下载

| 文件 | 大小 | SHA-256 |
| --- | ---: | --- |
| [Augit-1.0.0-rc.18-win-x64-portable.zip](https://github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.18/Augit-1.0.0-rc.18-win-x64-portable.zip) | 39,299,514 B | `f5f2a64c071cc548d013e82ef3514d7bfd805f862ce10892ac4dbaa9ca8f1340` |
| [update.json](https://github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.18/update.json) | 432 B | `9cbd5eaa8f7ba24996ab31dd130309fb1765a2078e3c9e42a10f772ff84e127b` |
| [update.json.sig](https://github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.18/update.json.sig) | 89 B | `fce291553cede27bdeeb0943a31664191342d0c075478a7c093247b4029f199a` |
| [SHA256SUMS.txt](https://github.com/Paranoid49/Augit/releases/download/v1.0.0-rc.18/SHA256SUMS.txt) | 265 B | `1a74fe5024baab2bfcf43048301f8fcf762f7941620830176502af64ff6e20e9` |

2026-11-29 通过匿名 GitHub 下载复核，GitHub 资产 digest 与 `SHA256SUMS.txt` 一致，`update.json` 使用内置公钥验签 **PASS**。

- **便携版**：自带 .NET 10.0.11 Runtime，不需要预装 .NET；只需系统已有 Microsoft Edge WebView2 Runtime。
- **自动更新资产**：`update.json` 和 `update.json.sig` 供应用检查更新使用；普通用户只需下载便携 zip。
- 设置和会话保存在 `%LOCALAPPDATA%\Augit`；替换程序目录不会丢失设置。
- Augit 自身未做 Authenticode 代码签名，SmartScreen 可能提示未知发布者；请用 `SHA256SUMS.txt` 核对下载完整性。更新清单另有独立 ECDSA 签名。

## 3. 验证摘要

- Release 构建：**PASS**，0 警告、0 错误。
- 本机 Release 单元测试（排除托管 runner 无法使用的 4 条 ConPTY 交互集成用例）：Core **77/77**、Shell **286/286**、Infrastructure **221/221**，合计 **584/584**。
- UI 资产一致性、脚本编码、文档声明、覆盖率、`dotnet format`、JavaScript 语法和 `git diff --check`：**PASS**。
- 本版 Rollback 箭头定向 `live-shell`：**19/19 PASS**（根/目录箭头 `position:static`，目录箭头按深度缩进且留在行内）。
- 本机预检包（构建提交 `d35b27b`）**PASS**：`39,299,511 B`，SHA-256 `ec0d99cb…`；ProductVersion `1.0.0-rc.18+d35b27b…`；真实启动窗口 **287.2ms**、首帧 **595.9ms**、关闭 **132ms**、退出码 0、无残留子进程。
- 官方发布资产匿名核对 **PASS**：zip `39,299,514 B` / SHA-256 `f5f2a64c…`，版本 `1.0.0-rc.18+9721c33…`；官方包真实启动窗口 **283.2ms**、首帧 **555.8ms**、关闭 **131.9ms**、退出码 0、无残留；`update.json` 验签 **PASS**。
- **全量 `live-shell` 本轮未作为全绿门禁**：历史断言基线仍有已知过期选择器；本版只以 Rollback 定向 19 条断言和真实应用验证为准，不把全量套件写成通过。

## 4. 自动更新

- rc.12 起内置签名自动更新；用户已确认 `rc.12→rc.13`、`rc.13→rc.14`、`rc.14→rc.15`、`rc.16→rc.17` 的公开升级路径完成。
- **`rc.17→rc.18` 仍需发布后复验**；`rc.15→rc.16` 仍未单独复验。本轮不把历史升级成功当作本版已通过。
- 启动后只后台检查一次；`File → Check for Updates…` 提供手动入口。
- 发现更新只显示通知；下载、校验签名/大小/SHA-256 和重启替换都需要用户操作，不静默升级。
- 便携目录必须可写；同一目录还有其它 Augit 窗口运行时更新会被拒绝。失败时保留或尝试恢复旧版本。
- 每次下载完整便携 zip（约 39 MB）；不做增量更新。
- 仍未做 Authenticode 签名；签名清单只保证更新来源和完整性，不代表 Windows SmartScreen 信任。

## 5. 平台与用户确认

- **Windows 10 22H2 x64**：用户于 2026-11-28 确认在公司实机连续运行多个 rc 版本，并完成 `rc.16→rc.17` 公开升级；rc.18 发布后仍需在该实机做一次启动与升级复验。
- **Windows 11 x64**：完成主界面、便携包、屏幕阅读器和性能基线验证。
- 干净虚拟机、真实缺少 WebView2、Narrator/JAWS/Braille、更多显示器拓扑仍按已知限制披露，不冒充通过。

## 6. 已知限制

完整清单见[已知限制](https://github.com/Paranoid49/Augit/blob/main/docs/known-limitations-1.0.0-rc.18.md)。重点：

- **未做 Authenticode 代码签名**，SmartScreen 可能提示未知发布者。
- WebView2 Runtime 仍是系统依赖；便携包不自动安装共享运行时。
- 自动更新需要可写的便携目录；断电/强杀更新器、磁盘满和杀毒软件拦截未完整复验。
- 原生模态窗口的渲染屏障会带来很短的打开/关闭延迟；设置窗口空白帧是独立路径。
- 80,000 行软换行会退回完整 DOM，首开可能数秒；屏幕阅读器离屏全文不能连续朗读。
- 分支切换等仅 Git 元数据变化而没有文件系统事件时，后台标签可能保留旧正文直到其路径再次变化或被选中。
- 已打开标签被外部删除时保留删除状态页，不自动关闭；这是已登记的产品差异。
- 不提供 Force Push、子模块、平台接口、Git Console 或遥测。

## 7. 反馈

通过 [GitHub Issues](https://github.com/Paranoid49/Augit/issues) 反馈。请附版本、复现步骤、期望/实际结果；异常退出时附 `%LOCALAPPDATA%\Augit\logs\augit.log` 末段，更新失败时附 `update.log` 末段（本机诊断日志，不上传；不包含文件内容或凭据）。
