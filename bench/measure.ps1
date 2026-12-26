# Measures BloodGit on disposable repositories. Finishes in under a minute.
#   measure.ps1 -Small <repo> -Large <repo> [-Runs 7] [-Bin <folder with the executables>]
param([string]$Small, [string]$Large, [int]$Runs = 5, [string]$Bin = "$PSScriptRoot\..\target\release")
$ErrorActionPreference = 'Stop'
$Bin = (Resolve-Path $Bin).Path
$work = "$PSScriptRoot\data\settings"; New-Item -ItemType Directory -Force $work | Out-Null
$env:BLOODGIT_SETTINGS_DIR = $work; $env:GIT_CONFIG_NOSYSTEM = '1'; $env:GIT_CONFIG_GLOBAL = "$work\gitconfig"
[IO.File]::WriteAllText($env:GIT_CONFIG_GLOBAL, "[user]`n name=Bench`n email=bench@example.invalid`n")
Add-Type @'
using System; using System.Text; using System.Diagnostics; using System.Threading; using System.Runtime.InteropServices;
public class Probe {
  delegate bool E(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(E e, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static IntPtr Window(int pid, string title) { IntPtr f = IntPtr.Zero;
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p != pid || !IsWindowVisible(h)) return true;
      var s = new StringBuilder(300); GetWindowTextW(h, s, 300); if (!s.ToString().Contains(title)) return true; f = h; return false; }, IntPtr.Zero); return f; }
  // Milliseconds from process creation to a visible window, and to a title showing the repository status.
  public static double[] Start(string exe, string args, out int pid) { var w = Stopwatch.StartNew(); var p = Process.Start(new ProcessStartInfo(exe, args) { UseShellExecute = false }); pid = p.Id; double a = 0, b = 0;
    while (w.ElapsedMilliseconds < 20000) { if (a == 0 && Window(p.Id, "") != IntPtr.Zero) a = w.Elapsed.TotalMilliseconds; if (Window(p.Id, "change") != IntPtr.Zero) { b = w.Elapsed.TotalMilliseconds; break; } Thread.Sleep(1); } return new[] { a, b }; }
}
'@
function Median($v) { $s = @($v | Sort-Object); [math]::Round($s[[math]::Floor($s.Count / 2)], 1) }
$rows = @()
foreach ($repo in @(@('small', $Small), @('large', $Large))) {
  $win = @(); $ready = @()
  for ($i = 0; $i -lt $Runs; $i++) {
    $id = 0; $t = [Probe]::Start("$Bin\bloodgit.exe", "`"$($repo[1])`"", [ref]$id); $win += $t[0]; $ready += $t[1]
    $p = Get-Process -Id $id
    if ($i -eq $Runs - 1) {
      Start-Sleep 4; $p.Refresh(); $m = "changes: working set $([math]::Round($p.WorkingSet64/1MB,1)) MB, private $([math]::Round($p.PrivateMemorySize64/1MB,1)) MB"
      $h = [Probe]::Window($id, 'change'); [void][Probe]::PostMessageW($h, 0x111, [IntPtr]103, [IntPtr]0); Start-Sleep 3; $p.Refresh()
      $m += "; history: working set $([math]::Round($p.WorkingSet64/1MB,1)) MB, private $([math]::Round($p.PrivateMemorySize64/1MB,1)) MB, handles $($p.HandleCount), threads $($p.Threads.Count)"
    }
    [void][Probe]::PostMessageW([Probe]::Window($id, ''), 0x10, [IntPtr]0, [IntPtr]0); [void]$p.WaitForExit(3000)
  }
  "$($repo[0]): window $(Median $win) ms, status loaded $(Median $ready) ms (median of $Runs)"; "  $m"
}
$ops = @(
  @('status', @('status'), @('status', '--porcelain=v2', '--branch', '--untracked-files=all')),
  @('log 200', @('log', '-n', '200'), @('log', '-200', '--format=%H %an %at %s')),
  @('diff', @('diff'), @('diff')),
  @('show HEAD', @('show', 'HEAD'), @('show', 'HEAD')),
  @('branches', @('branches'), @('for-each-ref')))
foreach ($repo in @(@('small', $Small), @('large', $Large))) {
  foreach ($o in $ops) {
    $a = @(); $b = @()
    for ($i = 0; $i -lt $Runs; $i++) {
      $x = $o[1]; $y = $o[2]
      $a += (Measure-Command { & "$Bin\bgit.exe" -C $repo[1] @x | Out-Null }).TotalMilliseconds
      $b += (Measure-Command { & git -C $repo[1] @y | Out-Null }).TotalMilliseconds
    }
    "{0,-6} {1,-10} bgit {2,7} ms   git {3,7} ms" -f $repo[0], $o[0], (Median $a), (Median $b)
  }
}
