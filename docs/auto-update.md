# 便携版自动更新

## 目标

Augit 只发布 self-contained 便携 zip，不提供安装器。便携版必须能在应用内完成：

1. 检查 GitHub Release 是否有更新；
2. 显示版本和非阻塞提示；
3. 下载便携 zip；
4. 校验签名、大小和 SHA-256；
5. 用户确认后重启并替换当前程序目录；
6. 替换失败时回滚并重启旧版本。

不静默安装，不在用户正在运行终端或 Git 操作时强制替换。

## 发布清单

每个 Release 除便携 zip 外还上传：

- `update.json`
- `update.json.sig`

`update.json` 的字段：

```json
{
  "schema": 1,
  "version": "1.0.0",
  "tag": "v1.0.0",
  "asset": "Augit-1.0.0-win-x64-portable.zip",
  "url": "https://github.com/Paranoid49/Augit/releases/download/v1.0.0/Augit-1.0.0-win-x64-portable.zip",
  "size": <便携包字节数>,
  "sha256": "<64 hex>",
  "notesUrl": "https://github.com/Paranoid49/Augit/releases/tag/v1.0.0",
  "publishedAt": "2026-11-29T12:00:00.0000000Z"
}
```

签名覆盖 `update.json` 的**原始 UTF-8 字节**。`update.json.sig` 是 Base64 编码的 ECDSA P-256 签名（P1363 r||s 格式）。客户端内置公钥位于
`src/Augit.Infrastructure/Updates/UpdateManifest.cs` 的 `UpdateTrust.PublicKeyBase64`。

签名私钥只保存为 GitHub Actions Secret `AUGIT_UPDATE_SIGNING_KEY`，格式为 PKCS#8 的 Base64；不得提交到仓库、日志或发布说明。

## 检查与下载

`UpdateService`：

1. 读取公开的 GitHub Releases Atom 源（`https://github.com/Paranoid49/Augit/releases.atom`）。它是静态订阅源，**不占用 GitHub REST API 的匿名配额（60 次/小时/IP）**，也符合产品规格「不接入 GitHub 托管平台 API」；
2. 从 Atom 条目取 Release tag，按 SemVer 选择最高版本（Atom 源同时包含正式 Release 与 Pre-release）；`1.0.0` 高于 `1.0.0-rc.18`，rc.18 客户端会收到正式版更新；
3. 用该 tag 直接下载 `update.json` 和 `update.json.sig`（发布资产下载链路，不经过 REST API）；
4. 先验签，再解析和校验 tag、版本、GitHub HTTPS 地址、大小和 SHA-256；
5. 只有版本高于当前版本才提示。

Atom 源解析失败、网络失败、403/429 限流和超时分别给出明确原因；不再把 `Response status code does not indicate success: 403 (rate limit exceeded)` 这类原始英文直接显示给用户。

下载时把便携 zip 写到：

```text
%LOCALAPPDATA%\Augit\updates\<version>\
```

并校验清单中的大小与 SHA-256。解压只接受根目录内路径，校验包内 `Augit.exe` 的 ProductVersion 与清单一致后才允许应用。

网页只能调用 `update/check`、`update/download`、`update/apply`；下载接口不接受网页提交的 URL 或清单，避免绕过验签。

## 替换与回滚

Windows 不允许运行中的 `Augit.exe` 覆盖自身，因此下载完成后：

1. 主程序启动暂存目录中的**新版本** `Augit.exe --apply-update --parent-pid <pid> --target <便携目录>`；
2. 新进程进入更新模式，不初始化 WebView2；
3. 等待旧进程退出；
4. 把旧目录重命名为同卷备份 `Augit.update-backup-<timestamp>`；
5. 复制暂存目录到原目录；
6. 启动新的 `Augit.exe`；
7. 等待新窗口出现；进程退出或 10 秒内没有窗口时恢复备份并重启旧版本；
8. 正常启动时清理成功更新留下的备份目录。

目标便携目录必须可写。如果程序放在 `Program Files`、只读盘或受策略保护的目录，更新会失败并尝试恢复旧版本；用户应放在用户可写的普通目录。还有同目录 Augit 窗口在运行时，更新会被拒绝，必须先关闭全部窗口。

设置和会话保存在 `%LOCALAPPDATA%\Augit`，不随程序目录替换而丢失。应用目录不应存放用户文件。

## 手动检查

主菜单提供 `File → Check for Updates…`：立即重新检查 GitHub Release，并在右下角通知中明确给出结果。

- 发现新版本：显示版本、当前版本和 `Download update`，与启动检查相同。
- 已是最新：显示当前版本为最新版本。
- 检查失败：显示具体原因（GitHub 不可达、代理/网络错误、签名或清单校验失败等），不再静默吞掉失败。
- 隔离实例（显式 `--settings-file` 或 `--user-data-folder`）会明确提示更新检查已禁用，需要正常启动应用。
- 手动检查只读查询，不自动下载、不自动安装；下载和重启仍由用户点击动作触发。

启动自动检查仍只执行一次且失败静默，避免离线或 GitHub 不可达打断正常使用；需要诊断网络时使用手动入口。

## 用户体验

启动完成后后台检查一次，不阻塞首屏。发现更新时显示通知：

```text
Augit 1.0.1 is available
You are using 1.0.0. Download the update, then restart Augit to install it.
[Download update]
```

下载完成后显示：

```text
Update ready
Augit 1.0.1 is ready. Restarting will close the current window and its terminal sessions.
[Restart and update]
```

更新不会自动杀掉正在运行的终端或 Git 操作；用户必须点击重启动作并自行确认终端会话会被关闭。

离线、GitHub 超时、签名失败、哈希不匹配或暂存失败都只显示错误通知，不改变当前程序目录。

## 发布签名

发布流水线使用：

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass `
  -File tools/update/create-release-manifest.ps1 `
  -Version <版本> `
  -Tag v<版本> `
  -ZipPath <便携 zip> `
  -OutputDirectory <发布目录>
```

脚本从 `AUGIT_UPDATE_SIGNING_KEY` 读取私钥并生成两个签名资产。缺少 Secret 时发布失败，不能发布未签名清单。

首次配置：

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File tools/update/generate-signing-key.ps1
```

把生成的私钥 Base64 写入 GitHub 仓库 Secret `AUGIT_UPDATE_SIGNING_KEY`；公钥写入 `UpdateTrust.PublicKeyBase64` 后重新构建。私钥另存于密码管理器，不进入仓库。

密钥轮换必须先发布一个同时信任旧/新公钥的过渡版本；当前客户端只内置一个公钥，不能在用户不知情时替换信任根。

## 边界

- 不做后台静默安装；必须用户确认重启。
- 不做增量更新，当前每次下载完整便携 zip（约 39 MB）。
- 依赖 GitHub Releases Atom 源和发布资产下载链路；中国大陆网络可能需要代理，失败不阻塞应用。Atom 源不受 REST API 60 次/小时的匿名配额限制，但 GitHub 仍可能临时限流或不可达，界面会显示可读原因并建议稍后重试或手动下载。
- 仍需系统 WebView2 Runtime；它是界面运行依赖，不随 Augit 更新。
- 仍未做 Authenticode 代码签名，SmartScreen 可能提示未知发布者；签名清单只保证更新来源和完整性，不等于 Windows 发布者信誉。
- Windows 10 22H2 实机日常使用与 `rc.17→rc.18`、`rc.18→1.0.0` 升级已由用户确认；更新失败回滚、断电/强杀更新器和真实缺少 WebView2 的条件仍未复验。
