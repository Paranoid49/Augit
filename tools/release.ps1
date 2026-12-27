param(
    [string]$OutputDirectory = 'artifacts',
    [string]$Version = '1.1.0',
    [string]$CargoTarget = 'x86_64-pc-windows-msvc'
)

$ErrorActionPreference = 'Stop'

function Assert-LockedRuntimeAsset {
    param(
        [string]$Path,
        [long]$ExpectedSize,
        [string]$ExpectedHash
    )

    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "锁定的运行时资产不存在：$Path"
    }
    $item = Get-Item -LiteralPath $Path
    if ($item.Length -ne $ExpectedSize) {
        throw "锁定的运行时资产大小不匹配：$Path"
    }
    $actualHash = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if (-not $actualHash.Equals($ExpectedHash, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "锁定的运行时资产哈希不匹配：$Path"
    }
}

function Copy-DistributionDocuments {
    param([string]$Root)

    foreach ($documentName in @('THIRD-PARTY-NOTICES.md', 'CHANGELOG.md', 'README.md', 'LICENSE', 'docs\rust-rewrite.md', "docs\release-notes-$Version.md")) {
        $source = Join-Path $repositoryRoot $documentName
        $destination = if ($documentName.StartsWith('docs\')) {
            Join-Path $Root 'docs'
        } else {
            $Root
        }
        if ($documentName.StartsWith('docs\')) {
            New-Item -ItemType Directory -Force -Path $destination | Out-Null
        }
        Copy-Item -LiteralPath $source -Destination (Join-Path $destination ([System.IO.Path]::GetFileName($documentName)))
    }

    # 旧版由 NuGet 包分发的 WebView2 许可证仍随包保留；Rust 绑定本身为 MIT。
    $webViewLicenseRoot = Join-Path $env:USERPROFILE '.nuget\packages\microsoft.web.webview2\1.0.3650.58'
    foreach ($pair in @(
        @('LICENSE.txt', 'licenses\Microsoft.Web.WebView2-LICENSE.txt'),
        @('NOTICE.txt', 'licenses\Microsoft.Web.WebView2-NOTICE.txt')
    )) {
        $source = Join-Path $webViewLicenseRoot $pair[0]
        if (Test-Path -LiteralPath $source -PathType Leaf) {
            Copy-Item -LiteralPath $source -Destination (Join-Path $Root $pair[1])
        }
    }
}

function Assert-DistributionFiles {
    param([string]$Root, [string]$Label)

    $requiredFiles = @(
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
        'CHANGELOG.md',
        'README.md',
        'LICENSE',
        'docs\rust-rewrite.md',
        "docs\release-notes-$Version.md"
    )
    foreach ($relativePath in $requiredFiles) {
        if (-not (Test-Path -LiteralPath (Join-Path $Root $relativePath))) {
            throw "$Label 缺少 $relativePath。"
        }
    }

    foreach ($asset in $runtimeAssetLock.assets) {
        $publishedPath = [System.IO.Path]::GetFullPath((Join-Path $Root $asset.publishPath))
        $rootPrefix = $Root.TrimEnd([System.IO.Path]::DirectorySeparatorChar) +
            [System.IO.Path]::DirectorySeparatorChar
        if (-not $publishedPath.StartsWith($rootPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "$Label 的锁定资产越过发布目录：$($asset.publishPath)"
        }
        Assert-LockedRuntimeAsset $publishedPath $asset.size $asset.sha256
    }

    if (@(Get-ChildItem -LiteralPath $Root -Recurse -File -Filter '*.pdb').Count -ne 0) {
        throw "$Label 不应包含调试符号。"
    }
    $forbidden = @('coreclr.dll', 'hostfxr.dll', 'hostpolicy.dll', 'Augit.runtimeconfig.json')
    foreach ($name in $forbidden) {
        if (Test-Path -LiteralPath (Join-Path $Root $name)) {
            throw "$Label 仍包含旧 .NET 产物 $name。"
        }
    }
}

$repositoryRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$outputRoot = if ([System.IO.Path]::IsPathRooted($OutputDirectory)) {
    [System.IO.Path]::GetFullPath($OutputDirectory)
} else {
    [System.IO.Path]::GetFullPath((Join-Path $repositoryRoot $OutputDirectory))
}
$repositoryPrefix = $repositoryRoot.TrimEnd([System.IO.Path]::DirectorySeparatorChar) +
    [System.IO.Path]::DirectorySeparatorChar
if (-not $outputRoot.StartsWith($repositoryPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw '发布输出目录必须位于项目目录内。'
}
if ($Version -notmatch '^\d+\.\d+\.\d+([-.][0-9A-Za-z.-]+)?$') {
    throw '版本号格式无效。'
}

$cargo = (Get-Command cargo -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (-not $cargo) {
    $fallback = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path -LiteralPath $fallback) { $cargo = $fallback }
}
if (-not $cargo) { throw '未找到 cargo，请先安装 Rust stable 与 MSVC Build Tools。' }

$stagingRoot = Join-Path $outputRoot 'staging'
$portableRoot = Join-Path $stagingRoot 'Augit'
$packageRoot = Join-Path $stagingRoot 'packages'
$portableArchive = Join-Path $outputRoot "Augit-$Version-win-x64-portable.zip"
$checksumsPath = Join-Path $outputRoot 'SHA256SUMS.txt'
$stagedPortableArchive = Join-Path $packageRoot ([System.IO.Path]::GetFileName($portableArchive))
$stagedChecksumsPath = Join-Path $packageRoot ([System.IO.Path]::GetFileName($checksumsPath))
$runtimeAssetLockPath = Join-Path $repositoryRoot 'tools\runtime-assets.lock.json'
$runtimeAssetLock = Get-Content -LiteralPath $runtimeAssetLockPath -Raw -Encoding UTF8 | ConvertFrom-Json
if ($runtimeAssetLock.version -ne 1 -or @($runtimeAssetLock.assets).Count -eq 0) {
    throw '运行时资产锁文件版本无效或没有资产。'
}
foreach ($asset in $runtimeAssetLock.assets) {
    $sourcePath = [System.IO.Path]::GetFullPath((Join-Path $repositoryRoot $asset.sourcePath))
    if (-not $sourcePath.StartsWith($repositoryPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "锁定的运行时资产越过项目目录：$($asset.sourcePath)"
    }
    Assert-LockedRuntimeAsset $sourcePath $asset.size $asset.sha256
}

if (Test-Path -LiteralPath $stagingRoot) {
    [System.IO.Directory]::Delete($stagingRoot, $true)
}
New-Item -ItemType Directory -Path $portableRoot -Force | Out-Null
New-Item -ItemType Directory -Path $packageRoot -Force | Out-Null
New-Item -ItemType Directory -Path $outputRoot -Force | Out-Null

try {
    $env:AUGIT_BUILD_VERSION = $Version
    & $cargo build --workspace --release --locked --target $CargoTarget
    if ($LASTEXITCODE -ne 0) { throw 'Rust Release 构建失败。' }

    $builtExecutable = Join-Path $repositoryRoot "target\$CargoTarget\release\Augit.exe"
    if (-not (Test-Path -LiteralPath $builtExecutable -PathType Leaf)) {
        throw "未找到 Release 可执行文件：$builtExecutable"
    }
    Copy-Item -LiteralPath $builtExecutable -Destination (Join-Path $portableRoot 'Augit.exe')

    $webTarget = Join-Path $portableRoot 'web'
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'web') -Destination $webTarget -Recurse
    $toolsTarget = Join-Path $portableRoot 'tools'
    $licensesTarget = Join-Path $portableRoot 'licenses'
    New-Item -ItemType Directory -Force -Path $toolsTarget, $licensesTarget | Out-Null
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'tools\ripgrep\win-x64\ripgrep-15.2.0-x86_64-pc-windows-msvc\rg.exe') `
        -Destination (Join-Path $toolsTarget 'rg.exe')
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'tools\ripgrep\win-x64\ripgrep-15.2.0-x86_64-pc-windows-msvc\LICENSE-MIT') `
        -Destination (Join-Path $licensesTarget 'ripgrep-LICENSE-MIT.txt')
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'tools\ripgrep\win-x64\ripgrep-15.2.0-x86_64-pc-windows-msvc\UNLICENSE') `
        -Destination (Join-Path $licensesTarget 'ripgrep-UNLICENSE.txt')
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'tools\xterm\xterm-6.0.0\LICENSE') `
        -Destination (Join-Path $licensesTarget 'xterm-LICENSE.txt')
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'tools\xterm\addon-fit-0.11.0\LICENSE') `
        -Destination (Join-Path $licensesTarget 'xterm-addon-fit-LICENSE.txt')
    Copy-Item -LiteralPath (Join-Path $repositoryRoot 'web\vendor\jetbrains-mono\OFL.txt') `
        -Destination (Join-Path $licensesTarget 'JetBrainsMono-OFL.txt')
    Copy-DistributionDocuments $portableRoot

    Assert-DistributionFiles $portableRoot '便携版'
    Compress-Archive -LiteralPath $portableRoot -DestinationPath $stagedPortableArchive -CompressionLevel Optimal

    $checksumLines = @($stagedPortableArchive) | ForEach-Object {
        $hash = (Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $([System.IO.Path]::GetFileName($_))"
    }
    [System.IO.File]::WriteAllText(
        $stagedChecksumsPath,
        ($checksumLines -join "`n") + "`n",
        [System.Text.UTF8Encoding]::new($false))

    [System.IO.File]::Copy($stagedPortableArchive, $portableArchive, $true)
    [System.IO.File]::Copy($stagedChecksumsPath, $checksumsPath, $true)
} finally {
    if (Test-Path -LiteralPath $stagingRoot) {
        [System.IO.Directory]::Delete($stagingRoot, $true)
    }
}
