# 2026-11-30 按需执行与性能优化

## 范围与基线

用户要求完成终端库按需加载、设置页精简与预热、当前正文刷新解耦、终端空闲开销、大文件软换行窗口化，并拆分便携版启动首帧波动。保持只读、现有产品行为、视觉和技术栈，不新增依赖。

起点为 `dsh` / `cb5cc6164f6daa2239c979ef6d33a54c6e40ab11`，工作区干净；实施分支 `codex/on-demand-performance`。本轮机器为 Windows 11 `10.0.26200`、Ryzen 7 8845HS，不能把结果延伸为 Windows 10 22H2 验证。

| 模块 | 状态 |
| --- | --- |
| 终端资源按需加载、空闲读取退避 | 第一批完成，见下文 |
| 设置页精简与预热 | 待实施 |
| 当前 Diff/文件刷新与 Git 查询解耦 | 待实施 |
| 大文件软换行可见行渲染 | 待实施 |
| 便携版启动阶段与首帧波动 | 待分析；CDP 就绪不等同屏幕首帧 |

## 第一批：终端

主入口不再预先加载 xterm 脚本、fit 插件和 CSS。`terminal-loader.js` 在首次打开时单飞加载、成功复用、失败可重试；等待期间关闭标签或更换工作区使旧请求失效，用户转向正文后不抢焦点。隐藏期间已经启动的 Shell 保留，显示时重挂原终端节点。

`terminal-poller.js` 在有输出或积压时以 60ms 间隔读取；无输出时逐步退避，可见上限 240ms、隐藏上限 1000ms。输入、显示和页面恢复唤醒读取，在途请求始终单飞。此前仅活动标签轮询，隐藏的活动标签仍每 60ms 查询；本批不宣称此前所有后台标签都轮询。不改变 Shell 生命周期、输出缓存或关闭语义。代价是无用户输入的零星输出可能等待最多约 240ms（可见）或 1000ms（隐藏）；连续输出恢复 60ms。

权威核对本地 `intellij-community/platform/execution-impl/src/com/intellij/terminal/TerminalEscapeKeyListener.java`：保留无修饰 Esc 返回正文、Tab 进入 Shell；不声称本地缺失的终端插件会话实现已经对齐。

### 测量与证据

使用已有正式便携目录的同一 `Augit.exe`，基线使用其随包 web，候选通过 `--web-root` 指向工作区。每次独立配置和 WebView2 profile，工作区为本仓库；这是候选 JavaScript 的真实外壳诊断，不是新发布包验收。按 before1、after1、after2、before2、before3、after3 顺序串行运行，没有并发构建或浏览器测试。

完整有效原始 JSON 保存在 [evidence/on-demand-2026-11-30](evidence/on-demand-2026-11-30/)，含每次 PID、端口、资源、进程树和清理结果。六轮均退出码 0、残留为空、临时目录已删除。

| 指标 | 基线三轮 | 候选三轮 | 结论 |
| --- | --- | --- | --- |
| CDP 页面就绪 ms | 2894.7 / 2873.7 / 2856.3 | 2960.5 / 2858.8 / 2877.1 | 中位 2873.7 → 2877.1，无启动改善证据 |
| 首次终端就绪 ms | 2138.6 / 2121.5 / 2130.5 | 2052.0 / 2068.1 / 2052.4 | 未见退化，样本少，不宣称显著提速 |
| 可见空闲读取次数 / 3s | 51 / 51 / 50 | 12 / 12 / 12 | 中位下降 76.5% |
| 隐藏空闲读取次数 / 3s | 50 / 50 / 50 | 3 / 3 / 3 | 下降 94% |
| 启动后进程树工作集 MiB | 955.6 / 967.2 / 964.3 | 956.0 / 941.8 / 950.2 | 不宣称稳定内存收益；含共享页，不是 USS |
| 关闭 ms | 325.0 / 277.2 / 263.1 | 339.4 / 268.9 / 313.2 | 均正常退出 |

三轮候选测量在最后焦点保护补充前，`live-data.js` SHA256 为 `29d7a7c43e8c7e8cb04f5dda092a53a06e19566ecf6d84c130c4d5cb042979d9`。最终代码另做一次真实复验（`terminal-final.json`，含全部源码 SHA256）：页面就绪 2887.6ms、终端 2061.3ms、空闲读取 12/3、关闭 269.6ms；PID 9948、端口 59945 均已释放，无残留。未额外把 CDP 截图当屏幕首帧证据。

### 测量事故与作废数据

早期脚本只按父 PID 归属，Windows 复用 PID 后误把原有 GameViewer（19396）、crashpad_handler（19068）及其 WebView2 归入本轮，清理时实际结束了 GameViewer 和 crashpad_handler。已向用户明确报告；用户原有 Augit（12008）仍运行，未擅自重启 GameViewer。该组及此前超时、截图失败、并发负载的诊断数据全部作废，不纳入表格。有效六轮是在事故之后相同桌面环境下测量，不能与事故前直接比较。

新增 `process-ownership.cjs`，父子链必须同时满足父 PID 和创建时间顺序，使用 BigInt 保留时间精度。清理仅由本次直接创建的子进程句柄负责；删除按疑似残留列表自动杀进程和 `taskkill /T` 路径。残留只按 PID + 创建时间核验和报错。两项单测覆盖旧父 PID 复用、时间精度。此次事故不能用测试通过抵消。

### 验证与哈希

终端 UI 全模块保留原 12 项断言并新增资源、竞态、失败重试、空闲、焦点保护，共 19 项通过；六个定向 Node 测试文件共 14 项通过。Shell 终端定向 7/7，耗时 73ms；全解构建 14.50s，0 警告 0 错误。共享资产审计、34 个 PowerShell 脚本编码、JS 语法和 `git diff --check` 通过。没有运行无关全量 UI，也未完成 Windows 10、混合 DPI、持续大吞吐压力和新发布包验证。

四个基线文件 MD5：`mockup.js=971A388706D1867A19C721912A3C3B2F`、`mockup.css=3D8456770FD4C834A82FCBA8A6ED10B7`、`live-data.js=B7C31ABB600994B6789CAB72343D637B`、`bridge.js=457EC3159FC3A91F727C20E27F43207E`。第一批结束仅 live-data 改为 `28CD554CB0306F50AB2A07C2AD60A986`。共享资产两侧 MD5 一致，另外 `current-find.js=A1966AF4231910C8D628272E2C4ABFA9`、`image-preview.js=BEF0375129064DAE3C526C265B66FBE8`，均未修改。

### 复验与启停命令

在仓库根目录 PowerShell 中设置本机 Playwright 路径（不作为产品依赖）：

```powershell
$pw = 'C:/Program Files/WindowsApps/OpenAI.CodexPrimaryRuntime.v26-1123-915-0_26.1123.915.0_x64__3k8sg7r9htsxt/dependencies/node/node_modules/playwright'
$env:AUGIT_BROWSER_EXECUTABLE = 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe'
node --test tools/audit/terminal-loader.test.cjs tools/audit/terminal-poller.test.cjs tools/audit/process-ownership.test.cjs tools/audit/settings-surface-entry.test.cjs tools/audit/terminal-geometry.test.cjs tools/audit/terminal-palette.test.cjs
node tools/audit/live-shell.spec.cjs $pw --terminal-performance-only
dotnet build Augit.slnx --no-restore --no-incremental /nodeReuse:false -v minimal
dotnet test tests/Augit.Shell.Tests --no-build --no-restore --filter 'FullyQualifiedName~ShellBridgeTerminal'
node tools/audit/measure-on-demand.cjs $pw 'D:/github/Augit/artifacts/release-1.0.0-local-verify/portable/Augit/Augit.exe' 'D:/github/Augit' 'artifacts/on-demand-2026-11-30/recheck.json' 1 'D:/github/Augit/web'
```

审计脚本 `finally` 自动关闭所启动的页面、浏览器、服务器、应用并删除独立临时配置/profile。真实测量正常退出使用 `window/close` 桥接；用户也可点击该测试窗口关闭按钮。手动启动/停止诊断实例时保留同一个进程对象，禁止按名称或整个 PID 子树清理：

```powershell
$testProcess = Start-Process -FilePath 'D:/github/Augit/artifacts/release-1.0.0-local-verify/portable/Augit/Augit.exe' -ArgumentList '--workspace D:/github/Augit --web-root D:/github/Augit/web' -WindowStyle Hidden -PassThru
# 仅关闭该对象代表的窗口，先保存对象，不能事后按进程名称猜测。
if (-not $testProcess.HasExited) { [void]$testProcess.CloseMainWindow(); [void]$testProcess.WaitForExit(15000) }
```

真实测量使用独立 settings/profile；上面的手动示例使用默认配置，通常会激活已有同工作区实例，应优先使用审计命令复验。有效 JSON 是持久证据，失败日志不是有效基准。
