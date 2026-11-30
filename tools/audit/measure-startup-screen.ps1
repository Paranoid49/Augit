param(
    [Parameter(Mandatory=$true)][string]$Exe,
    [Parameter(Mandatory=$true)][string]$Output,
    [int]$Pairs = 3,
    [switch]$EnableCdp,
    [switch]$NoTrace
)
$ErrorActionPreference = 'Stop'
function Get-StartupContentInterval($Frames, [double]$WindowMs) {
  if (-not $Frames.Count -or -not $Frames[-1].foreground -or -not $Frames[-1].pixels.Length) { throw 'final foreground sample missing' }
  $final=$Frames[-1]
  $previousMs=$WindowMs
  $interval=$null
  foreach ($frame in $Frames) {
    if ($frame.pixels.Length -ne $final.pixels.Length) { throw 'sample dimensions changed' }
    $different=0
    for ($i=0; $i -lt $final.pixels.Length; $i++) { if ($frame.pixels[$i] -ne $final.pixels[$i]) { $different++ } }
    $frame['differentFraction']=$different/$final.pixels.Length
    if (-not $interval -and $frame.foreground -and $frame.differentFraction -lt .005) { $interval=@($previousMs,$frame.ms) }
    $previousMs=$frame.ms
  }
  return $interval
}
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class StartupScreen {
  public delegate bool EnumProc(IntPtr h, IntPtr p);
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int L,T,R,B; }
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr d);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
  public static IntPtr MainFor(uint target) {
    IntPtr best=IntPtr.Zero;
    EnumWindows(delegate(IntPtr h, IntPtr p) {
      uint id; GetWindowThreadProcessId(h,out id); Rect r;
      if(id==target && IsWindowVisible(h) && GetWindowRect(h,out r) && r.R-r.L>700 && r.B-r.T>400) best=h;
      return true;
    },IntPtr.Zero);
    return best;
  }
}
'@
[void][StartupScreen]::SetThreadDpiAwarenessContext([IntPtr](-4))
$exePath = (Resolve-Path -LiteralPath $Exe).Path
$outPath = [IO.Path]::GetFullPath($Output)
[void][IO.Directory]::CreateDirectory($outPath)
$temp = Join-Path ([IO.Path]::GetTempPath()) ('Augit-startup-screen-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($temp)
$report = [ordered]@{ exe=$exePath; cdp=[bool]$EnableCdp; trace=(-not $NoTrace); samples=@(); limitation='33ms polling plus capture overhead; pixel equivalence to final editor crop (final PNG must be inspected), not OCR or input latency. First process is not an OS cache cold boot.' }
try {
$repo = Join-Path $temp 'repo'
[void][IO.Directory]::CreateDirectory($repo)
$rows = 1..60 | ForEach-Object { "STARTUP_PROBE line $_ - ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz 0123456789" }
[IO.File]::WriteAllText((Join-Path $repo 'probe.txt'), ($rows -join "`n"), [Text.UTF8Encoding]::new($false))
& git -C $repo init -q
if ($LASTEXITCODE -ne 0) { throw 'fixture git init failed' }
  for ($pair=0; $pair -lt $Pairs; $pair++) {
    $profile = Join-Path $temp "profile-$pair"
    foreach ($mode in @('fresh','reused')) {
      $sample = [ordered]@{ pair=$pair; mode=$mode; screen=@(); stages=$null; cleanup=@{} }
      $report.samples += $sample
      $traceDirectory = Join-Path $temp "trace-$pair-$mode"
      [void][IO.Directory]::CreateDirectory($traceDirectory)
      $start = [Diagnostics.ProcessStartInfo]::new()
      $start.FileName=$exePath; $start.UseShellExecute=$false; $start.CreateNoWindow=$true
      $start.WorkingDirectory=[IO.Path]::GetDirectoryName($exePath)
      $start.Arguments='--workspace "'+$repo+'" --open probe.txt --no-session-restore --theme Light --width 1180 --height 760 --settings-file "'+(Join-Path $temp 'settings.json')+'" --user-data-folder "'+$profile+'"'
      if (-not $NoTrace) { $start.EnvironmentVariables['AUGIT_STARTUP_TRACE_DIRECTORY']=$traceDirectory }
      else { $start.EnvironmentVariables.Remove('AUGIT_STARTUP_TRACE_DIRECTORY') }
      if ($EnableCdp) { $start.Arguments += ' --browser-args "--remote-debugging-port=0"' }
      $clock=[Diagnostics.Stopwatch]::StartNew()
      $process=[Diagnostics.Process]::Start($start)
      $sample.pid=$process.Id
      $handle=[IntPtr]::Zero
      $owned=@()
      try {
        while ($clock.ElapsedMilliseconds -lt 45000 -and $handle -eq [IntPtr]::Zero) {
          if ($process.HasExited) { throw ('early process exit '+$process.ExitCode) }
          $handle=[StartupScreen]::MainFor([uint32]$process.Id)
          if ($handle -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 15 }
        }
        if ($handle -eq [IntPtr]::Zero) { throw 'window missing' }
        $sample.windowMs=$clock.Elapsed.TotalMilliseconds
        [void][StartupScreen]::SetForegroundWindow($handle)
        $bounds=[StartupScreen+Rect]::new()
        [void][StartupScreen]::GetWindowRect($handle,[ref]$bounds)
        $sample.bounds=@($bounds.L,$bounds.T,$bounds.R,$bounds.B)
        $width=$bounds.R-$bounds.L; $height=$bounds.B-$bounds.T
        $bitmap=[Drawing.Bitmap]::new($width,$height)
        $graphics=[Drawing.Graphics]::FromImage($bitmap)
        try {
          while ($clock.ElapsedMilliseconds -lt 6500) {
            $graphics.CopyFromScreen($bounds.L,$bounds.T,0,0,[Drawing.Size]::new($width,$height))
            $at=$clock.Elapsed.TotalMilliseconds
            $white=0; $dark=0; $total=0
            $pixels=[Collections.Generic.List[int]]::new()
            for ($y=[int]($height*.22); $y -lt [int]($height*.52); $y+=5) {
              for ($x=[int]($width*.45); $x -lt [int]($width*.85); $x+=5) {
                $pixel=$bitmap.GetPixel($x,$y); $total++
                $pixels.Add($pixel.ToArgb())
                if ($pixel.R -gt 235 -and $pixel.G -gt 235 -and $pixel.B -gt 235) { $white++ }
                if ($pixel.R -lt 128 -and $pixel.G -lt 128 -and $pixel.B -lt 128) { $dark++ }
              }
            }
            $foreground=[StartupScreen]::GetForegroundWindow() -eq $handle
            $sample.screen += @{ms=$at; white=$white/$total; dark=$dark/$total; foreground=$foreground; pixels=$pixels.ToArray()}
            Start-Sleep -Milliseconds 33
          }
          $bitmap.Save((Join-Path $outPath "$pair-$mode-final.png"),[Drawing.Imaging.ImageFormat]::Png)
          $sample['contentIntervalMs']=@(Get-StartupContentInterval $sample.screen $sample.windowMs)
          foreach ($frame in $sample.screen) { $frame.Remove('pixels') }
        } finally { $graphics.Dispose(); $bitmap.Dispose() }
        if (-not $sample.contentIntervalMs) { throw 'stable editor pixels not observed' }
        if (-not $NoTrace) {
          $deadline=[DateTime]::UtcNow.AddSeconds(15)
          do {
            $traceFile=Get-ChildItem -LiteralPath $traceDirectory -Filter '*.json' | Select-Object -First 1
            if ($traceFile) { try { $sample.stages=Get-Content -LiteralPath $traceFile.FullName -Raw | ConvertFrom-Json } catch {} }
            if (-not $sample.stages) { Start-Sleep -Milliseconds 50 }
          } while (-not $sample.stages -and [DateTime]::UtcNow -lt $deadline)
          if (-not $sample.stages) { throw 'startup trace missing' }
        }
        $all=@(Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,CreationDate,Name)
        $rootRow=$all | Where-Object { $_.ProcessId -eq $process.Id }
        if ($rootRow) {
          $owned=@($rootRow)
          for ($i=0; $i -lt $owned.Count; $i++) {
            $parent=$owned[$i]
            $owned+=@($all | Where-Object { $_.ParentProcessId -eq $parent.ProcessId -and $_.CreationDate -ge $parent.CreationDate -and $_.ProcessId -notin $owned.ProcessId })
          }
        }
      } finally {
        if (-not $process.HasExited) {
          [void][StartupScreen]::PostMessage($handle,0x0010,[IntPtr]::Zero,[IntPtr]::Zero)
          if (-not $process.WaitForExit(15000)) { $sample.cleanup.forced=$true; $process.Kill(); [void]$process.WaitForExit(5000) }
        }
        $sample.cleanup.exitCode=$process.ExitCode
        $process.Dispose()
        $exitDeadline=[DateTime]::UtcNow.AddSeconds(15)
        do {
          Start-Sleep -Milliseconds 400
          $alive=@(Get-CimInstance Win32_Process)
          $left=@($owned | Where-Object { $saved=$_; $alive | Where-Object { $_.ProcessId -eq $saved.ProcessId -and $_.CreationDate -eq $saved.CreationDate } })
        } while ($left.Count -gt 0 -and [DateTime]::UtcNow -lt $exitDeadline)
        $sample.cleanup.survivors=@($left | Select-Object ProcessId,Name)
        if ($left.Count) { throw 'owned processes survived; no automatic tree kill performed' }
      }
      Write-Output (@{pid=$sample.pid; mode=$mode; pair=$pair; windowMs=$sample.windowMs; content=$sample.contentIntervalMs; cleanup=$sample.cleanup} | ConvertTo-Json -Depth 5 -Compress)
    }
  }
} catch {
  $report.error=$_.ToString()
  Write-Output ('SAMPLING_ERROR '+$_.ToString())
  throw
} finally {
  $resolved=[IO.Path]::GetFullPath($temp)
  $prefix=[IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')+'\'
  if (-not $resolved.StartsWith($prefix,[StringComparison]::OrdinalIgnoreCase) -or [IO.Path]::GetFileName($resolved) -notlike 'Augit-startup-screen-*') { throw 'invalid cleanup path' }
  for ($attempt=0; $attempt -lt 20 -and (Test-Path -LiteralPath $resolved); $attempt++) {
    try { Remove-Item -LiteralPath $resolved -Recurse -Force } catch { Start-Sleep -Milliseconds 500 }
  }
  $report.temporaryRemoved= -not (Test-Path -LiteralPath $resolved)
  [IO.File]::WriteAllText((Join-Path $outPath 'report.json'),($report | ConvertTo-Json -Depth 12),[Text.UTF8Encoding]::new($false))
  if (-not $report.temporaryRemoved) { throw ('cleanup incomplete: '+$resolved) }
}
