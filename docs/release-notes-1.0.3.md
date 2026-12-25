# Augit 1.0.3 发布说明

- 发布日期：2026-12-25
- 版本类型：正式版
- 构建来源：GitHub Actions 从 `v1.0.3` 标签构建、验证并签名更新清单。
- 支持平台：Windows 10 22H2 x64、Windows 11 x64。

## 修复

工具窗口标题的横线按钮现在始终隐藏所在区域，不再受正文焦点或当前活动工具归属影响；再次点击工具轨即可恢复原工具类型。

- Project、Commit、Git 日志、文件历史、分支比较与 Terminal 共用这一隐藏语义，隐藏时显式指定目标工具。
- 隐藏 Terminal 只收起底部区域，不结束终端会话；恢复后保留终端工具类型。文件历史隐藏仍按既有规则释放预览正文。
- 移除 Project、Commit、Git 日志、文件历史及 JSON 工具栏中没有实际动作的三点占位；保留 Terminal 的 More Actions 菜单与历史筛选/工具溢出入口，主窗口最小化保持独立。
- 保留正文与未变化区域，不因隐藏动作重绘或丢失当前内容。

## 验证与限制

发布前 82 项标题动作单元测试与 46 项相关回归测试通过。真实 WebView2 中覆盖 Project、Commit、Git 日志、文件历史、分支比较、Terminal 六类工具的隐藏与恢复：正文节点保持，Terminal 的 start/stop 次数不变，真实的 More Actions 菜单仍可用；完整记录见 [工具窗口标题动作修复记录](https://github.com/Paranoid49/Augit/blob/v1.0.3/docs/tool-window-actions-2026-12-04.md)。流水线另执行 Release 构建、非 ConPTY 单元测试、共享资源、便携包内容与版本验证、更新清单验签。

本轮未完成 Windows 10、正式 Windows 11 版本矩阵、深色及混合 DPI 验证，不宣称全平台像素一致。历史工具栏审计脚本仍存在英文化菜单的旧断言债务，本版未为迁就该断言修改产品行为。既有已知限制不因本版发布而视为解决。

## 下载

<!-- RELEASE_ASSETS -->

仅提供Windows x64自包含便携包，自带.NET 10.0.11；系统需有WebView2 Runtime。不提供安装器，未做Authenticode代码签名。自动更新清单具有独立ECDSA签名；下载与重启替换需要用户操作。

已有用户可通过应用内检查更新获取版本，或下载便携包解压运行。Augit仍不提供内置文本编辑和保存，不接入AI。
