# 当前文件项目定位

## 范围与参考

用户要求复原 PyCharm 项目工具栏的 Select Opened File。原有按钮、靶心轮廓和提示已存在，但实现只查当前可见树行，未展开父目录。本批补齐实际行为，不更改布局、CSS、图标或技术栈。

本地权威 `D:/github/intellij-community` 提交 `576e32820af82f97529d70f9269726803a27c016`：

- `platform/projectView/shared/src/actions/SelectFileActionServiceImpl.kt`：工具栏动作取活动编辑器；没有编辑器时禁用，快捷键提示来自 Select In 菜单。
- `platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewImpl.java`：手动调用 scrollFromSource。
- 同目录 `SelectInProjectViewImpl.kt`：手动请求 requestFocus=true。

本机 PyCharm 2026.2.1 实际点击：docs 折叠时定位 product-spec.md，展开目录、滚动显示并蓝色选中，正文标签不变。Augit 前台隔离实例也已观察到目标行可见并蓝色选中、正文不变。不是全主题、全DPI逐像素配对验证，不能宣称100%像素一致。截图中的 Alt+F1, 1 属于菜单快捷键，本次只交付用户要求的点击动作，不展示未实现快捷键。

## 实现

当前活动普通文档或工作区比较标签提供目标路径，不使用后台 live.document。仅按祖先链读取目录，复用缓存；全部合法后一次性展开并只刷新 side。分帧插入完成后选中、滚动、聚焦，follow=false 避免比较标签跟随；正文节点、标签数、当前标签身份保持不变。

无活动文件时原位禁用。禁止绝对路径、越界片段、.git 和目录链接穿越。目标不在目录结果中时保留原选择。用户新指针、键盘、滚轮输入、切换标签或目录/工作区代次变化会取消旧请求。没有新增依赖、定时扫描或自动跟随。

## 验证

- 定向 Node 测试：定位22项，加刷新与区域隔离24项，共46项通过。覆盖不存在文件、链接、大小写/分隔符、失效请求、前后台路径、分帧排序及不触发正文跟随。
- 真实 WebView2：350个同级文件，根折叠后主动定位，仅请求 docs、docs/deep；目标可见且获得焦点；正文DOM及标签保持原样；重复折叠定位新增目录请求0次。无未捕获异常，退出码0，归属进程无残留，临时配置及仓库已删除。见 `evidence/project-reveal-2026-12-04/live-final.json` 与 `live-visible.json`。
- 首次截图步骤因 CDP 截图超时失败，保留 `live.json`，不计通过；其清理完成。后续改用桌面工具观察真实窗口，没有掩盖失败。
- 共享资产一致性、JS语法和 git diff --check 通过。未修改 C#，使用已有 Debug 外壳显式加载当前 web，没有重新构建或运行无关全量 .NET 测试。
- 当前系统报告10.0.26300，仅本机观察，不宣称Windows 10、正式Windows 11版本矩阵、深色及混合DPI均通过。

## 基线与哈希

代码基线 `3aea1e503dbcc9fe2043918b180e2eabc58036d0`，修改前工作区干净。

| 文件 | 修改前MD5 | 修改后MD5 |
| --- | --- | --- |
| live-data.js | 05D4E8C8988CDBA3198924BFDCDCECB6 | AF5BBEAC0F2DD070FFDBD6BBC85C67A4 |
| mockup.js | C7ACE35A0151361D3B69DC996F9DFAFF | 不变 |
| mockup.css | 24AEFD00F7F3039F3D5C98F33C6CA56A | 不变 |
| bridge.js | 457EC3159FC3A91F727C20E27F43207E | 不变 |

## 复验与启停

仓库根目录执行；脚本自带 finally，正常通过 window/close 关闭自己启动的隔离实例，必要时只停止直接创建的进程对象，关闭CDP并删除独立临时目录，不结束用户现有Augit或PyCharm。

```powershell
node --test tools/audit/project-reveal.test.cjs tools/audit/workspace-change-render.test.cjs tools/audit/status-region-scope.test.cjs
# $pw 指向当前环境的 Playwright 模块目录。
node tools/audit/project-reveal-live.cjs $pw D:/github/Augit/src/Augit.Shell/bin/Debug/net10.0-windows/win-x64/Augit.exe D:/github/Augit/artifacts/project-reveal/report.json D:/github/Augit/web
# 手动启动：只创建新实例；停止命令只作用于所返回对象。
$p = Start-Process D:/github/Augit/src/Augit.Shell/bin/Debug/net10.0-windows/win-x64/Augit.exe -ArgumentList '--workspace D:/github/Augit --web-root D:/github/Augit/web' -WindowStyle Hidden -PassThru
if (-not $p.HasExited) { [void]$p.CloseMainWindow(); [void]$p.WaitForExit(15000) }
$p.Dispose()
```

本次不发布新版本，不替换用户安装目录。
