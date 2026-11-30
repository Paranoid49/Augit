const { test } = require('node:test');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');

// 只执行解析器提取的纯函数，测试不启动外壳、不截屏、不创建临时目录。
const setup = `
$ErrorActionPreference = 'Stop'
$tokens=$null; $errors=$null
$ast=[Management.Automation.Language.Parser]::ParseFile((Join-Path (Get-Location) 'tools/audit/measure-startup-screen.ps1'),[ref]$tokens,[ref]$errors)
$function=$ast.Find({param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Get-StartupContentInterval'},$true)
if (-not $function -or $errors.Count) { throw 'function missing or script invalid' }
Invoke-Expression $function.Extent.Text
`;
function run(script) {
  return execFileSync('powershell', ['-NoProfile', '-NonInteractive', '-Command', setup + script],
    { encoding: 'utf8', windowsHide: true }).trim();
}

test('背后窗口相同像素及前台空白不能提前判为正文，保留相邻采样区间', () => {
  const result = JSON.parse(run(`
$frames=@(
  @{ms=100;foreground=$false;pixels=@(10,20,30)},
  @{ms=200;foreground=$true;pixels=@(255,255,255)},
  @{ms=300;foreground=$true;pixels=@(10,20,30)},
  @{ms=400;foreground=$true;pixels=@(10,20,30)}
)
@{interval=@(Get-StartupContentInterval $frames 50); fractions=@($frames | ForEach-Object {$_.differentFraction})} | ConvertTo-Json -Compress
`));
  assert.deepEqual(result.interval, [200, 300]);
  assert.deepEqual(result.fractions, [0, 1, 0, 0]);
});

test('拒绝末帧失去前台及中途采样尺寸变化', () => {
  assert.equal(run(`
$rejected=0
try { Get-StartupContentInterval @(@{ms=100;foreground=$false;pixels=@(1)}) 0 } catch { $rejected++ }
try { Get-StartupContentInterval @(@{ms=100;foreground=$true;pixels=@(1,2)},@{ms=200;foreground=$true;pixels=@(1)}) 0 } catch { $rejected++ }
$rejected
`), '2');
});
