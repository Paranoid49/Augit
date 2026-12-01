# 2026-11-30 按需执行与性能优化

## 范围与基线

用户要求完成终端库按需加载、设置页精简与预热、当前正文刷新解耦、终端空闲开销、大文件软换行窗口化，并拆分便携版启动首帧波动。保持只读、现有产品行为、视觉和技术栈，不新增依赖。

起点为 `dsh` / `cb5cc6164f6daa2239c979ef6d33a54c6e40ab11`，工作区干净；实施分支 `codex/on-demand-performance`。本轮机器为 Windows 11 `10.0.26200`、Ryzen 7 8845HS，不能把结果延伸为 Windows 10 22H2 验证。

| 模块 | 状态 |
| --- | --- |
| 终端资源按需加载、空闲读取退避 | 第一批完成，见下文 |
| 设置页精简与预热 | 第三批完成，见下文 |
| 当前 Diff/文件刷新与 Git 查询解耦 | 第二批完成，见下文 |
| 大文件软换行可见行渲染 | 第四批完成，见下文 |
| 便携版启动阶段与首帧波动 | 第五批完成分段调查；`.local` 导航延迟经隔离对照支持，正式域名未迁移 |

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

## 第二批：文件与 Diff 刷新解耦

状态、历史和引用各自使用单飞串行队列；在途变化合并为下一次查询。文件批次仍串行读取磁盘，但不等待无关 Git 查询。当前正文先应用，再处理后台标签和已加载目录；同值纯文本不替换模型。当前文件确实缺失或读取失败时才等待本批状态判定删除。保留标签身份、关闭及新读取保护；Diff 保留完整比较上下文，后台比较不重绘前台正文，旧工作区及过期请求应答丢弃。刷新诊断的 applied 阶段现在表示正文区域应用，不表示所有 Git 列表均完成。

真实外壳对照使用同一个既有正式 exe、独立小仓库和 profile，基线为 e2742b7 的 live-data.js，其余网页一致。观察的是写文件到 DOM 出现新文本，不是桌面像素首帧。两份原始 JSON 为 refresh-baseline.json、refresh-candidate.json。

| 场景 | 基线三次 ms | 候选三次 ms |
| --- | --- | --- |
| 正常查询 | 168.2 / 130.7 / 128.7 | 104.0 / 73.7 / 69.0 |
| 对 Git 只读请求人为延迟 1500ms | 1689.2 / 1653.0 / 1715.0 | 36.4 / 52.4 / 44.8 |

正常中位 130.7→73.7ms；人为延迟证明正文不再依赖 Git 返回。后者并发负载也不同，不解释为慢 Git 能加速产品。真实测量覆盖普通文件；Diff 覆盖浏览器受控场景。两轮 PID 22476/26396、端口 59035/49874，退出码 0、残留为空、临时目录已删除。测量后补充 Diff 生命周期和前台保护，最终代码由定向自动化覆盖，尚待最终新包实机验收。

最终 8 个 Node 文件 55/55（312ms），浏览器刷新模块 12 项（8.34s）通过。扩展验证中原有 diff-first-hunk.test.cjs 的“连接尖端位于块顶部”失败；本批未修改其测试或 mockup.js，在内存执行 e2742b7 的函数同样得到 50% 而非期望 0%，确认属于既有差异。未改视觉迁就测试，不宣称全部相关测试通过。

本批四文件 MD5 仅 live-data 由 28CD554CB0306F50AB2A07C2AD60A986 变为 91133223D4F799BF849F0E165612A0E4，其余及共享资产两侧哈希与第一批相同。无新增依赖。Windows 10、完整模态像素连续帧、全仓库压力和最终发布包均未在本批验证。

早期测量曾因 CDP 页面尚未导航而失败，数据作废；脚本已等待页面并正确识别 signalCode。一个临时目录 C:\Users\wl024\AppData\Local\Temp\Augit-refresh-perf-2UN2Lk 未能清理：两次精确路径删除均被自动审批以“blocked by policy”拒绝，未绕过。其测试进程已退出；用户原有 Augit PID 12008 不属于本任务，仍保留。不能宣称本任务零临时残留。

复验命令（$pw 沿用第一批定义；脚本 finally 关闭本次启动的浏览器、服务器和应用）：

```powershell
node --test tools/audit/refresh-queue.test.cjs tools/audit/background-document-refresh.test.cjs tools/audit/workspace-change-delivery.test.cjs tools/audit/workspace-change-render.test.cjs tools/audit/document-batch-render.test.cjs tools/audit/document-stale-failure.test.cjs tools/audit/diff-initial-loading.test.cjs tools/audit/diff-request-lifetime.test.cjs
node tools/audit/live-shell.spec.cjs $pw --refresh-performance-only
node tools/audit/measure-refresh-decoupling.cjs $pw 'D:/github/Augit/artifacts/release-1.0.0-local-verify/portable/Augit/Augit.exe' 'artifacts/on-demand-2026-11-30/refresh-recheck.json' 'D:/github/Augit/web'
```

正常停止通过 window/close；手动停止方式见第一批保留进程对象的命令，禁止按名称结束用户实例。

## 第三批：设置页独立运行时与预热时机

共享字体/图标与设置模板分别抽到 ui-foundation.js/settings-view.js；设置草稿、分类、搜索、保存和主题逻辑由 settings-controller.js 唯一实现，主窗注入工作区副作用，独立入口 settings-surface.js 不加载主工作区。54 份静态场景更新脚本引用；CSS 不变。共享资产审计增加两对文件。不增加运行时依赖。

预热从环境/导航阶段移至主内容就绪并获得绘制机会之后，立即排队；显式开窗不等待此信号。试验过 1200ms 固定延时，首次开窗更慢，已经撤销。不能把 requestAnimationFrame 与任务队列通知称为桌面首帧完成。

有效证据 settings-baseline-instrumented.json / settings-after-content.json：独立设置实际请求 JS 文件合计 1,415,781 → 126,638 字节，减少 91.1%。WebView2 resource timing 的 decodedBodySize 恒为零，字节数改由实际请求路径对应文件大小计算。request→原生 ready 三次分别 294.2/247.8/268.9ms 与 498.3/260.5/248.1ms；没有稳定开窗提速证据，首次候选更慢。主网页 ready 3768.8→3753.1ms，不构成启动提速。候选使用 Debug 原生构建、基线为旧正式 exe，比较存在构建差异，待最终 Release 包复验。

额外 settings-focus.json / settings-baseline-focus.json 对照：搜索框 document.activeElement 在双方三次开窗后均未保持为输入框（等待2秒亦然）。记录为既有真实外壳/CDP 焦点未通过项，不能把浏览器功能通过写成原生焦点验收。分类切换、字号 Apply、主题预览取消及关闭重开通过；四份测量均正常退出、无归属进程残留、临时目录删除。settings-final.json 是等待焦点失败的诊断，不作为性能数据。

自动化：36 项设置 Node、18 项浏览器（含独立入口浅/深主题）、75 项 Shell 定向测试通过；构建零警告错误（强制13.97s，最终增量4.23s），两个C#文件格式检查通过。verify-settings-extraction.cjs 对 64b3dd2 与当前的主窗/正文/设置/dirty设置、浅深两主题共8景截图 SHA256逐一一致。两个广泛视觉脚本有既有失败：typography 期望5项菜单而双方实际3项；offline-icons第二次点击菜单的旧选择器在双方首次展开后都不存在。对照证据 settings-equivalence.json 保留，不修改产品迎合失效脚本。

基线四文件见第二批；本批 mockup.js MD5 F807A0DD11E75B2A58184598C9709EC5、live-data.js D892761C4CE8002D56B15487686ED10A；mockup.css 与 bridge.js 不变。六对脚本/样式共享资产字节一致，编码与 git diff --check 通过。Windows10、桌面连续帧、混合DPI未验证。

复验（$pw 同前；所有脚本 finally 自动关闭其服务器/浏览器/应用，手动启停见第一批）：

```powershell
node tools/audit/live-shell.spec.cjs $pw --settings-performance-only
node tools/audit/verify-settings-extraction.cjs $pw artifacts/settings-equivalence.json
node --test tools/audit/settings-prewarm.test.cjs tools/audit/settings-hidden-startup.test.cjs tools/audit/settings-open-singleflight.test.cjs tools/audit/settings-save-close.test.cjs tools/audit/settings-surface-entry.test.cjs tools/audit/settings-typography-reload.test.cjs
dotnet test tests/Augit.Shell.Tests --no-build --no-restore --filter 'FullyQualifiedName~IndependentSettings|FullyQualifiedName~SettingsStageTrace|FullyQualifiedName~ShellBridgeSettings|FullyQualifiedName~ShellAuditIsolation'
node tools/audit/measure-settings-on-demand.cjs $pw src/Augit.Shell/bin/Debug/net10.0-windows/win-x64/Augit.exe artifacts/settings-recheck.json D:/github/Augit/web
```

## 第四批：大文件软换行窗口

使用原有全文 UTF-16 偏移模型，软换行不再销毁控制器并创建全部行。变高 Fenwick 索引保存估计/实测行高；视口加8行缓冲只测实际节点，前方校正保持首个可见逻辑行及行内位置，末尾校正保持底部。宽度、字体、行距及换行开关改变时重建估计，不创建离屏节点。开关保持全文选择和查找；Find 定位到实际字符矩形，避免超长单行只露出行首。PageUp/Down 按视口像素移动，指针选择按浏览器字符命中再换算全文偏移。

未测量行高是估计值，因此滚动条总长度随访问区域校正；单个超长逻辑行仍整体创建文本节点，未实现行内分片。全文模型和高度数组仍按行数占用内存。本批不声称解决所有极端长行性能或 NVDA 连续全文朗读问题，也未修改预览截断阈值或只读语义。权威核对 SoftWrapModelImpl.java 的逻辑/视觉映射与 reinitSettings、SoftWrapRecalculationManager.kt 的字体/Tab重算；窗口实现是 Augit 自身方案，不声称照搬 IDEA。

同一既有正式外壳、独立仓库、实际 UTF-8 文件 10,548,893 字节/80,000行，对照 dfecc6c 与候选 web。有效 JSON wrap-baseline-instrumented.json / wrap-candidate-instrumented.json：

| 指标 | 基线三次 | 候选三次 |
| --- | --- | --- |
| 同步点击及布局 ms | 1935.8 / 1927.5 / 1650.5 | 14.8 / 8.6 / 8.1 |
| 加两次动画帧的完成 ms | 3076.7 / 3781.5 / 3023.3 | 2003.6 / 1460.1 / 1479.4 |
| 行节点 | 80000 / 80000 / 80000 | 18 / 25 / 25 |

同步阶段中位减少99.6%，含帧等待中位减少51.9%。页面均 visible/focused，仍有约1.5秒帧等待，不能把同步8.6ms宣称为用户可见响应。真实末行跳转和全文复制通过。四轮（含未拆分计时的初轮）全部正常退出、无进程残留、临时目录删除；结果为CDP诊断，不是桌面像素首帧。

浏览器34项通过：原30项全文操作和新增4项混排/Tab/空行与全DOM高度相等、超长单行命中、宽度/字体锚点、跨换行指针选择。80,000行浏览器切换3733→43ms，只作为另一环境诊断。高度索引随机200次更新与朴素前缀和/位置查找对照通过。共享资产、JS语法、diff空白检查通过。广泛警告横幅脚本 verify-ux-large-file-preview 在旧中文文案断言失败，当前实际为英文；本批未改横幅函数或文案，不以更改视觉稿使其通过。

本批四文件 MD5：mockup.js F807A0DD11E75B2A58184598C9709EC5→C7ACE35A0151361D3B69DC996F9DFAFF；mockup.css 3D8456770FD4C834A82FCBA8A6ED10B7→24AEFD00F7F3039F3D5C98F33C6CA56A；live-data.js D892761C4CE8002D56B15487686ED10A→004C6130DF95EF51C00DEB51C809224A（仅注释）；bridge.js仍457EC3159FC3A91F727C20E27F43207E。共享六对资产字节一致，无新增依赖。

```powershell
node --test tools/audit/large-text-height-index.test.cjs
node tools/audit/live-shell.spec.cjs $pw --large-text-only
node tools/audit/measure-wrap-on-demand.cjs $pw artifacts/release-1.0.0-local-verify/portable/Augit/Augit.exe artifacts/wrap-recheck.json D:/github/Augit/web
# 基线在末尾加 dfecc6c；脚本自行关闭测试外壳并删除隔离文件，手动启停见第一批。
```

## 第五批：启动分段调查与最终便携包复验

新增 `StartupStageTrace`：仅当 `AUGIT_STARTUP_TRACE_DIRECTORY` 指向已经存在的绝对目录时启用，最多记录32个阶段，使用单调时钟并异步导出一次。记录主程序、原生窗口、WebView2环境、控制器、脚本注册、导航与主内容就绪；不记录文件内容，也不改变启动成功判定。网页另有5个 `performance.mark`，分别表示启动、工作区就绪、渲染器就绪、交互就绪及获得绘制机会。`Main` 之前的运行时加载不在原生计时范围内，`content-ready` 和动画帧回调均不等同桌面像素首帧。

### 桌面像素与原生阶段

`measure-startup-screen.ps1` 使用独立小仓库、60行文本、独立设置和浏览器 profile，无CDP，按新建/复用profile成对启动。持续采样6.5秒，比较编辑区采样点与最终正文图像，差异小于0.5%且处于前台时登记相邻采样区间。名义等待33ms，实际包含像素读取开销，间隔约140–170ms；这不是60fps视频、OCR或输入延迟测试，也不是操作系统冷缓存测试。8张最终图像已人工检查，均为测试文本正文，见 [截图总览](evidence/on-demand-2026-11-30/startup-contact.png)。

| 模式 | 正文像素首次匹配最终状态的区间 ms |
| --- | --- |
| 新profile，第1/2/3对 | [3296.4,3459.3] / [3180.9,3331.2] / [3271.0,3405.6] |
| 复用profile，第1/2/3对 | [2856.8,3002.7] / [2876.4,3045.9] / [2912.5,3064.7] |

主窗口从进程启动到发现约269–371ms。以原生追踪起点计，环境就绪181–232ms，控制器446–491ms，导航本身2067–2106ms；内容就绪为新profile约3088–3123ms、复用约2701–2721ms。profile复用差异主要出现在导航完成到内容就绪这一段，本轮没有进一步归因到某个浏览器内部组件。

带CDP的最终便携包终端复验提供另一条时间线：HTML `responseEnd=9ms`，首批CSS/JS请求约2012ms才开始，自身请求仅约1–6ms；网页启动标记2033.8ms，工作区2171.7ms，渲染器2240.9ms，交互2247.0ms，绘制机会2253.9ms。无CDP也有约2秒导航耗时，因此不能只归咎于CDP或JS体积。

### `.local` 域名隔离对照

[微软 SetVirtualHostNameToFolderMapping 文档](https://learn.microsoft.com/en-us/dotnet/api/microsoft.web.webview2.core.corewebview2.setvirtualhostnametofoldermapping) 明确写道：使用 `.local` 顶级域名可能造成导航延迟，建议尽可能避免。Augit 当前映射为 `augit.local`。

临时仅将 `ShellWindow.DefaultVirtualHost` 改为 `augit.test`，以同一源码、Release、自包含.NET 10.0.11构建单独实验目录；构建后立即还原源码。无CDP的一对对照：新profile正文区间[1326.3,1469.7]ms、复用[855.4,997.6]ms；导航分别105.5ms和78.2ms，原生内容就绪分别1140.3ms和708.8ms。这个有限对照强烈支持 `.local` 是当前约2秒固定导航等待的原因，但没有证明所有设备或所有启动波动都由它引起。

**正式域名未改，也不把实验提速计入交付版本。** 直接换源会隔离已有 `localStorage`，其中存有 `augit.project.colors` 和 `augit.log.text.history`。后续实施应先设计可重试、保留旧数据的迁移，再验证升级前后颜色、历史和回滚行为。本次目标中的“调查并拆分”已形成证据，未把有数据迁移影响的产品改动混入诊断批次。实验DLL哈希保存在 `startup-source-sha256.json`，实验目录的删除被自动审批拒绝，仍留在 `artifacts/on-demand-2026-11-30/host-test`，不得当作交付版本使用。日常Release输出已经强制重建（20.64s，零警告错误），使用原来的 `.local` 域名。

有效原始报告为 [正常域名三对](evidence/on-demand-2026-11-30/startup-screen-matrix/report.json) 和 [实验域名一对](evidence/on-demand-2026-11-30/startup-host-test/report.json)。早期按白色/深色比例识别正文的 `startup-screen`、`startup-screen-final` 数据会误认背后窗口，全部作废；不纳入上述区间。当前判据的测试明确覆盖背后相同像素、前台空白、末帧失去前台和尺寸变化；最终正文仍需人工检查。

### 最终包与验证范围

正式构建脚本生成的本地验收包为 `artifacts/on-demand-2026-11-30/release/Augit-1.0.0-win-x64-portable.zip`，39,308,219字节，SHA256 `1e88dbd15573f34292aa12c1361357dc05cc189511658778eb11dbd16632dc14`。它是本轮本地验证产物，未发布或安装替换用户版本。信息版本为 `1.0.0+8589dd0`，实际还包含本批当时未提交的启动诊断，不能仅凭版本字符串重建它；对应源码哈希另行入库。`verify-portable-package -SkipLaunch` 检查资源集合、哈希和版本通过，真实启动由下列独立复验覆盖。

| 最终包复验 | 结果 |
| --- | --- |
| 终端 | 页面就绪2888.2ms，终端首次2179.7ms；可见/隐藏空闲读取每3秒12/3次，输入输出与关闭通过 |
| 设置 | 请求JS共126,636字节；三次request→ready为575.6/241.6/238.1ms；分类、Apply、主题取消、重开通过，初始搜索焦点仍未通过 |
| 8万行软换行 | 同步18.4/10.3/7.8ms，含双帧2002.4/1482.8/1480.2ms，行节点18/25/25；末尾定位与全文复制通过 |
| 普通文件刷新 | 正常108.6/69.7/111.8ms，延迟Git查询1500ms时32.4/39.0/53.6ms；当前正文不等待无关Git |

四项报告 `release-*.json` 均保存PID、端口和退出检查；退出码0、无归属进程残留、临时目录已删。终端复验直接使用包内默认web；另外三项显式指向同一包内web，没有以工作区web替换。真实Diff刷新本轮仍只在浏览器受控场景验证，不能扩大为新包全部Diff组合的实机验收。

阶段性收尾触发一次完整Shell测试：288/288通过（12s），受影响Node集合102/102通过（2.01s），四组浏览器18+12+34+19项通过。强制全解构建28.77s，零警告错误；4个本批C#文件格式检查、JS语法、六对共享资产、35个PowerShell脚本编码与空白检查通过。没有重复运行无关Core/Infrastructure全量测试。早先登记的Diff连接尖端、两个菜单脚本和预览横幅旧文案失败仍是未解决项，不能声称整个仓库全绿。

本批仅 `live-data.js` MD5 从 `004C6130DF95EF51C00DEB51C809224A` 变为 `05D4E8C8988CDBA3198924BFDCDCECB6`；`mockup.js=C7ACE35A0151361D3B69DC996F9DFAFF`、`mockup.css=24AEFD00F7F3039F3D5C98F33C6CA56A`、`bridge.js=457EC3159FC3A91F727C20E27F43207E` 未变。所有计时只代表本机Windows 11、200%DPI环境；Windows 10、混合DPI、NVDA连续全文朗读、极端长单行和持续大吞吐未完成验证。没有稳定启动、设置首次打开或内存改善的证据。

### 复验、启停与资源清理

在仓库根目录运行，`$pw` 取第一批定义。脚本保留本次创建的进程对象，正常发送关闭，`finally` 检查退出并删除独立profile；禁止按进程名称或疑似PID树结束用户应用。

```powershell
$exe = 'D:/github/Augit/artifacts/on-demand-2026-11-30/package/portable/Augit/Augit.exe'
$web = 'D:/github/Augit/artifacts/on-demand-2026-11-30/package/portable/Augit/web'
powershell -NoProfile -File tools/audit/measure-startup-screen.ps1 -Exe $exe -Output artifacts/startup-recheck -Pairs 3
node tools/audit/measure-on-demand.cjs $pw $exe D:/github/Augit artifacts/terminal-recheck.json 1
node tools/audit/measure-settings-on-demand.cjs $pw $exe artifacts/settings-recheck.json $web
node tools/audit/measure-wrap-on-demand.cjs $pw $exe artifacts/wrap-recheck.json $web
node tools/audit/measure-refresh-decoupling.cjs $pw $exe artifacts/refresh-recheck.json $web
node --test tools/audit/startup-screen-analysis.test.cjs
dotnet test tests/Augit.Shell.Tests --no-build --no-restore
```

手动启动与停止使用独立状态，避免激活用户现有实例；关闭后才删除自己创建的目录：

```powershell
$auditRoot = Join-Path ([IO.Path]::GetTempPath()) ('Augit-manual-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($auditRoot)
$testProcess = Start-Process -FilePath $exe -ArgumentList @('--workspace D:/github/Augit', '--no-session-restore', ('--settings-file "' + $auditRoot + '/settings.json"'), ('--user-data-folder "' + $auditRoot + '/profile"')) -WindowStyle Hidden -PassThru
# 停止命令：只关闭上面创建的实例；未退出时不删除目录。
if (-not $testProcess.HasExited) { [void]$testProcess.CloseMainWindow(); [void]$testProcess.WaitForExit(15000) }
if ($testProcess.HasExited) { $testProcess.Dispose(); Remove-Item -LiteralPath $auditRoot -Recurse -Force }
```

本轮早期进程归属事故见第一批，实际误关用户GameViewer及其crashpad_handler，不能以之后测试通过抵消。最终核对保留用户原有 `D:\Augit\Augit.exe`（PID12008）；测试应用、服务器和构建进程均已结束。有效JSON/PNG与验收包属于明确保留的交付证据。

仍有两处任务临时目录未能删除：`C:\Users\wl024\AppData\Local\Temp\Augit-refresh-perf-2UN2Lk` 与 `C:\Users\wl024\AppData\Local\Temp\Augit-startup-screen-6711574bb2124726990f64eea00baf95`。精确删除被自动审批以“blocked by policy”拒绝，未改用其它工具绕过；相关测试进程已退出。清理要求因此尚未全部完成，不能把Goal标为全部完成，也不能宣称零临时残留。

收尾删除任务产物目录的命令也被自动审批以“blocked by policy”拒绝，命令未执行。以下目录仍留在 `D:\github\Augit\artifacts\on-demand-2026-11-30`：`host-test`、`icons`、`large-preview`、`startup-screen`、`startup-screen-final`、`startup-screen-equivalent`。其中前者是仅供对照的实验构建；其余为已作废或已被正式证据替代的截图/诊断材料。未换用其它工具删除。最终端口61958、49672、62485、63315均无监听者，任务测试进程未残留；原有Augit仍为PID12008。其他原始JSON与日志保留用于审计成功及失败过程，只有正文明确引用的有效样本参与结论。

### Goal 恢复后的清理复核

恢复后再次核对这8处路径。`large-preview` 确认为空目录且不是符号链接，已使用不带递归参数的 `Remove-Item -LiteralPath` 删除，并确认路径不存在。其余7处仍存在，内容最后修改时间均在原任务测量期间；没有发现路径内符号链接或当前进程引用。

对 `host-test` 再次尝试限定单个绝对路径，并增加路径、符号链接和进程引用检查，仍被自动审批以“blocked by policy”拒绝，命令未执行。没有通过其它工具绕过；因此当前待清理数由8降为7，Goal仍不能标为完成。两处临时profile，以及 `host-test`、`icons`、`startup-screen`、`startup-screen-final`、`startup-screen-equivalent` 需在删除限制解除后清理。此次没有更改产品源码或启动测试进程；已验证的功能与性能结论不变。当前路径、进程及端口检查见 [恢复清理记录](evidence/on-demand-2026-11-30/cleanup-resumed.json)。
### 2026-12-01 用户清理后的最终验收

用户确认已完成清理后，恢复收尾并只读复核上述全部8处任务临时路径：均已不存在，相关路径没有进程引用，测量端口61958、49672、62485、63315均无监听。本次没有启动应用、服务器或后台测试进程，没有新增临时资源；工作区在记录更新前干净。此前各节“仍留在”“尚未完成”的清理状态仅代表当时检查结果，以本节及 [最终清理证据](evidence/on-demand-2026-11-30/cleanup-completed.json) 为准。

五项优化及启动调查已经完成，清理阻碍已解除，Goal 可以完成。仅新增收尾文档和证据，执行差异空白与记录结构检查，不重复功能测试。已有性能结论、已知基线失败和未验证平台范围保持不变；正式域名仍为 augit.local，实验域名迁移不属于本轮交付。
