# Verify a Rust portable package: inventory, web and locked assets, no legacy .NET payload,
# and optionally a real launch and close check.
param(
    [Parameter(Mandatory = $true)][string]$PortableZip,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [string]$ExpectedVersion = '',
    [string]$RepoRoot = '',
    [switch]$SkipLaunch
)

$ErrorActionPreference = 'Stop'

function Get-RelativeFiles {
    param([string]$Root)
    $prefix = $Root.TrimEnd([System.IO.Path]::DirectorySeparatorChar) + [System.IO.Path]::DirectorySeparatorChar
    return @(Get-ChildItem -LiteralPath $Root -Recurse -File | ForEach-Object {
        $_.FullName.Substring($prefix.Length).Replace('\', '/')
    } | Sort-Object)
}

if ($RepoRoot -eq '') {
    $RepoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
}
$RepoRoot = [System.IO.Path]::GetFullPath($RepoRoot)
$PortableZip = [System.IO.Path]::GetFullPath($PortableZip)
$OutDir = [System.IO.Path]::GetFullPath($OutDir)
if (-not (Test-Path -LiteralPath $PortableZip -PathType Leaf)) { throw "Portable zip missing: $PortableZip" }

$report = [ordered]@{
    startedAt = (Get-Date).ToString('o')
    portableZip = $PortableZip
    portableZipSize = (Get-Item -LiteralPath $PortableZip).Length
    portableZipSha256 = ''
    expectedVersion = $ExpectedVersion
    extractedRoot = ''
    missingFiles = @()
    webMismatches = @()
    lockedAssetFailures = @()
    forbiddenFiles = @()
    launch = [ordered]@{ executed = $false }
    result = 'RUNNING'
}

$extractRoot = Join-Path $OutDir 'portable'
if (Test-Path -LiteralPath $extractRoot) { Remove-Item -LiteralPath $extractRoot -Recurse -Force }
New-Item -ItemType Directory -Path $extractRoot -Force | Out-Null
$report.portableZipSha256 = (Get-FileHash -LiteralPath $PortableZip -Algorithm SHA256).Hash.ToLowerInvariant()
Expand-Archive -LiteralPath $PortableZip -DestinationPath $extractRoot -Force
Get-ChildItem -LiteralPath $extractRoot -Recurse -File | Unblock-File

$top = @(Get-ChildItem -LiteralPath $extractRoot)
$packageRoot = $extractRoot
if ($top.Count -eq 1 -and $top[0].PSIsContainer) { $packageRoot = $top[0].FullName }
$report.extractedRoot = $packageRoot

$required = @(
    'Augit.exe',
    'web\index.html',
    'web\src\mockup.js',
    'web\src\mockup.css',
    'web\src\live-data.js',
    'web\src\bridge.js',
    'web\vendor\xterm\xterm.js',
    'web\vendor\xterm\xterm.css',
    'web\vendor\xterm\addon-fit.js',
    'web\vendor\jetbrains-mono\JetBrainsMono-Regular.woff2',
    'web\vendor\jetbrains-mono\JetBrainsMono-Bold.woff2',
    'web\vendor\jetbrains-mono\JetBrainsMono-Italic.woff2',
    'web\vendor\jetbrains-mono\JetBrainsMono-BoldItalic.woff2',
    'web\vendor\jetbrains-mono\OFL.txt',
    'tools\rg.exe',
    'licenses\ripgrep-LICENSE-MIT.txt',
    'licenses\ripgrep-UNLICENSE.txt',
    'licenses\Microsoft.Web.WebView2-LICENSE.txt',
    'licenses\Microsoft.Web.WebView2-NOTICE.txt',
    'licenses\xterm-LICENSE.txt',
    'licenses\xterm-addon-fit-LICENSE.txt',
    'licenses\JetBrainsMono-OFL.txt',
    'THIRD-PARTY-NOTICES.md',
    'README.md',
    'LICENSE',
    'CHANGELOG.md',
    'docs\rust-rewrite.md'
)
$report.missingFiles = @($required | Where-Object { -not (Test-Path -LiteralPath (Join-Path $packageRoot $_) -PathType Leaf) })
if ($ExpectedVersion -ne '') {
    $releaseNotes = "docs\release-notes-$ExpectedVersion.md"
    if (-not (Test-Path -LiteralPath (Join-Path $packageRoot $releaseNotes) -PathType Leaf)) {
        $report.missingFiles += $releaseNotes
    }
}

# Packaged web/ must match the repository byte-for-byte in both directions.
$repoWeb = Join-Path $RepoRoot 'web'
$packagedWeb = Join-Path $packageRoot 'web'
$repoFiles = Get-RelativeFiles $repoWeb
$packagedFiles = Get-RelativeFiles $packagedWeb
foreach ($name in @($repoFiles + $packagedFiles | Sort-Object -Unique)) {
    $left = Join-Path $repoWeb $name
    $right = Join-Path $packagedWeb $name
    if (-not (Test-Path -LiteralPath $left -PathType Leaf) -or -not (Test-Path -LiteralPath $right -PathType Leaf)) {
        $report.webMismatches += $name
        continue
    }
    if ((Get-FileHash -LiteralPath $left -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $right -Algorithm SHA256).Hash) {
        $report.webMismatches += $name
    }
}

$lockPath = Join-Path $RepoRoot 'tools\runtime-assets.lock.json'
$lock = Get-Content -LiteralPath $lockPath -Raw -Encoding UTF8 | ConvertFrom-Json
foreach ($asset in $lock.assets) {
    $target = Join-Path $packageRoot ($asset.publishPath.Replace('/', '\'))
    if (-not (Test-Path -LiteralPath $target -PathType Leaf)) {
        $report.lockedAssetFailures += $asset.publishPath
        continue
    }
    $item = Get-Item -LiteralPath $target
    $hash = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($item.Length -ne $asset.size -or $hash -ne $asset.sha256) {
        $report.lockedAssetFailures += $asset.publishPath
    }
}

foreach ($forbidden in @('Augit.dll', 'Augit.Core.dll', 'Augit.Infrastructure.dll', 'Augit.runtimeconfig.json', 'coreclr.dll', 'hostfxr.dll', 'hostpolicy.dll')) {
    if (Test-Path -LiteralPath (Join-Path $packageRoot $forbidden)) { $report.forbiddenFiles += $forbidden }
}
$pdbCount = @(Get-ChildItem -LiteralPath $packageRoot -Recurse -File -Filter '*.pdb').Count
if ($pdbCount -ne 0) { $report.forbiddenFiles += "*.pdb($pdbCount)" }

$exe = Join-Path $packageRoot 'Augit.exe'
$productVersion = ''
if (Test-Path -LiteralPath $exe -PathType Leaf) {
    $productVersion = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
}
$report.productVersion = $productVersion
$versionMismatch = $false
if ($ExpectedVersion -ne '' -and $productVersion -ne '') {
    $versionMismatch = -not $productVersion.Split('+')[0].Equals($ExpectedVersion, [System.StringComparison]::OrdinalIgnoreCase)
}

if (-not $SkipLaunch -and (Test-Path -LiteralPath $exe -PathType Leaf)) {
    $report.launch.executed = $true
    $launchRoot = Join-Path $OutDir 'launch-fixture'
    if (Test-Path -LiteralPath $launchRoot) { Remove-Item -LiteralPath $launchRoot -Recurse -Force }
    $workspace = Join-Path $launchRoot 'workspace'
    $profile = Join-Path $launchRoot 'webview2'
    $settings = Join-Path $launchRoot 'settings.json'
    New-Item -ItemType Directory -Path $workspace, $profile -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $workspace 'README.md') -Value "# Rust shell launch fixture`n" -Encoding utf8
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class AugitNative {
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);
}
'@
    $process = $null
    try {
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = $exe
        $psi.Arguments = "--workspace `"$workspace`" --settings-file `"$settings`" --user-data-folder `"$profile`" --no-session-restore --width 1180 --height 760"
        $psi.UseShellExecute = $false
        $psi.WorkingDirectory = $packageRoot
        $process = [System.Diagnostics.Process]::Start($psi)
        $deadline = (Get-Date).AddSeconds(20)
        $handle = [IntPtr]::Zero
        while ((Get-Date) -lt $deadline) {
            if ($process.HasExited) { break }
            $process.Refresh()
            $handle = $process.MainWindowHandle
            if ($handle -ne [IntPtr]::Zero) { break }
            Start-Sleep -Milliseconds 150
        }
        $report.launch.pid = $process.Id
        $report.launch.windowAppeared = ($handle -ne [IntPtr]::Zero)
        $children = @(Get-CimInstance Win32_Process | Where-Object { $_.ParentProcessId -eq $process.Id })
        $report.launch.directChildren = @($children | ForEach-Object { $_.Name })
        $report.launch.webViewRunning = @($children | Where-Object { $_.Name -eq 'msedgewebview2.exe' }).Count -gt 0
        Start-Sleep -Milliseconds 1800
        if ($handle -ne [IntPtr]::Zero) {
            [void][AugitNative]::PostMessage($handle, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
        }
        $exited = $process.WaitForExit(10000)
        if (-not $exited -and $handle -eq [IntPtr]::Zero) {
            # If no window appeared, only terminate the process started by this check.
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
            $exited = $process.WaitForExit(3000)
        }
        $report.launch.cleanExit = [bool]$exited
        $report.launch.exitCode = if ($exited) { $process.ExitCode } else { $null }
    } finally {
        if ($process -and -not $process.HasExited) {
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Milliseconds 300
        if (Test-Path -LiteralPath $launchRoot) { Remove-Item -LiteralPath $launchRoot -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

$launchFailed = $report.launch.executed -and (-not $report.launch.windowAppeared -or -not $report.launch.cleanExit)
$failed = $report.missingFiles.Count -gt 0 -or $report.webMismatches.Count -gt 0 -or
    $report.lockedAssetFailures.Count -gt 0 -or $report.forbiddenFiles.Count -gt 0 -or
    $versionMismatch -or $launchFailed
$report.result = if ($failed) { 'FAIL' } else { 'PASS' }
$reportPath = Join-Path $OutDir 'rust-package-report.json'
$report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $reportPath -Encoding utf8
$report | ConvertTo-Json -Depth 8
if ($failed) { exit 1 }
