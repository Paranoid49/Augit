# 工具窗口标题动作修复（2026-12-04）

## 范围与依据

用户要求删除截图中 Git 标题无效三点并修复旁边隐藏按钮，同时排查同类问题。本轮覆盖 Project、Commit、Git Log、文件历史、分支比较、Terminal 的标题动作及 JSON 空菜单；保留真实终端菜单、历史筛选/工具溢出和主窗口最小化。

基线：分支 `codex/on-demand-performance`，HEAD `5e94622922f6b1b5db1fe459bef8285becf52f67`，开始时工作区干净。本地 IntelliJ 参考提交 `576e32820af82f97529d70f9269726803a27c016`，`platform/platform-impl/src/com/intellij/ide/actions/HideToolWindowAction.kt`：隐藏工具而非最小化应用。本轮未重新进行 PyCharm 实机视觉比对，不声称像素级复原。

## 实现

- 13 处标题隐藏按钮通过 `data-tool-hide` 明确所属区域，点击处理严格限制在工具标题内。
- 标题隐藏统一复用现有工具轨布局路径，但显式设置要隐藏的工具，不再依赖之前的活动归属。已经隐藏时重复执行无副作用。
- 保留正文及未变化区域，不结束终端；恢复保持工具类型。文件历史隐藏仍释放预览正文，遵守既有产品规则。
- 移除 Project/Commit/JSON 及 Git 类标题无处理逻辑的三点；同步视觉稿与运行时，不修改 CSS。
- 框架审计的过期固定按钮总数改为按区域验证，并精确核对项目标题动作列表。

## 哈希（MD5，修改前 → 修改后）

| 文件 | 前 | 后 |
| --- | --- | --- |
| mockup.js（视觉稿与运行时一致） | C7ACE35A0151361D3B69DC996F9DFAFF | 40CE88030740C1FCB5D259AD0D5E0BEB |
| mockup.css（未改） | 24AEFD00F7F3039F3D5C98F33C6CA56A | 24AEFD00F7F3039F3D5C98F33C6CA56A |
| live-data.js | AF5BBEAC0F2DD070FFDBD6BBC85C67A4 | A2DD783698218F53B7EEB9DB34911E69 |
| bridge.js（未改） | 457EC3159FC3A91F727C20E27F43207E | 457EC3159FC3A91F727C20E27F43207E |

## 验证

- `node --test tools/audit/tool-window-actions.test.cjs`：82/82，约 0.37 秒；两侧工具与全部历史变体、活动归属、幂等、独立收起恢复、模板动作约束。
- `node --test tools/audit/project-reveal.test.cjs tools/audit/workspace-change-render.test.cjs tools/audit/status-region-scope.test.cjs`：46/46，约 0.23 秒。
- `node tools/audit/tool-window-actions-live.cjs <Playwright路径> <Debug外壳路径> docs/evidence/tool-window-actions-2026-12-04/live.json D:/github/Augit/web`：六类工具通过；真实 WebView2 约 30 秒，使用现有 Debug 外壳加载当前网页。两种历史变体由受控布局进入，不代表历史查询入口端到端覆盖。故意在活动归属指向另一区域时程序化点击标题，避免鼠标 focusin 掩盖终端旧错误。验证正文节点保持、终端 start/stop 次数不变及真实 More Actions 菜单。
- `node tools/verify-ux-frame-buttons.cjs <Playwright路径> <Edge路径>`：修正旧总数断言后 24/24 通过，约一分钟；主题、字号、缩放与终端加载状态矩阵。
- `node tools/verify-ux-history-toolbar.cjs <Playwright路径> <Edge路径>`：未通过，约 30 秒；旧脚本第 71 行仍按中文“新建分支…”寻找已英文化菜单，不是本轮删除的空标题菜单。未以修改产品绕过此断言，本轮保留为已知审计债务。
- `node --check web/src/live-data.js`、`node --check web/src/mockup.js`、`verify-ui-assets.ps1`、`verify-script-encoding.ps1`、`git diff --check` 通过。
- 未运行整个仓库全量、发布构建或正式 Windows 10/11 平台矩阵；本机实际系统为 10.0.26300。未声称所有应用按钮均已端到端验证。本次不发布新版本。

## 清理与复验

真实外壳 PID 18884 正常退出（exitCode 0），所属进程 survivors 为空，临时仓库与 profile 已删除；CDP 端口 61817 已无监听。两项浏览器审计均在 finally 关闭各自 context/browser，没有启动测试服务器。

手动启动当前网页（PowerShell）：

```powershell
$p = Start-Process -PassThru -FilePath 'D:/github/Augit/src/Augit.Shell/bin/Debug/net10.0-windows/win-x64/Augit.exe' -ArgumentList '--workspace D:/github/Augit --web-root D:/github/Augit/web --no-session-restore'
```

停止：优先点击该测试窗口右上角关闭按钮；或对同一 PowerShell 中保存的进程句柄执行以下命令（仅用于自己启动的实例）：

```powershell
if (-not $p.HasExited) { $null = $p.CloseMainWindow(); $p.WaitForExit() }
```

自动化脚本自身负责 finally 正常关闭、必要时仅终止其子进程句柄、检查归属进程和删除隔离临时目录。
