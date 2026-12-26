# Measures any desktop app the same way: time to first visible window, memory of its whole
# process tree once settled, and size on disk. Used for both BloodGit and GitHub Desktop.
#   app.ps1 -Exe <path> [-Arguments <text>] [-Folder <install folder>] [-Runs 5] [-Settle 8]
# Only processes started by this script are closed.
param([string]$Exe, [string]$Arguments = '', [string]$Folder = '', [int]$Runs = 5, [int]$Settle = 8)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices;
public class Win { delegate bool E(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(E e, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static IntPtr Of(int pid) { IntPtr f = IntPtr.Zero; EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p != pid || !IsWindowVisible(h)) return true; f = h; return false; }, IntPtr.Zero); return f; } }
'@
function Tree($id) {
  $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId; $ids = @($id); $i = 0
  while ($i -lt $ids.Count) { $ids += @($all | Where-Object { $_.ParentProcessId -eq $ids[$i] -and $_.ProcessId -notin $ids } | ForEach-Object { [int]$_.ProcessId }); $i++ }
  $ids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }
}
$times = @(); $ws = @(); $private = @(); $count = 0
for ($r = 0; $r -lt $Runs; $r++) {
  $info = New-Object Diagnostics.ProcessStartInfo $Exe, $Arguments; $info.UseShellExecute = $false
  $clock = [Diagnostics.Stopwatch]::StartNew(); $p = [Diagnostics.Process]::Start($info)
  while ([Win]::Of($p.Id) -eq [IntPtr]::Zero -and $clock.ElapsedMilliseconds -lt 30000) { Start-Sleep -Milliseconds 1 }
  $times += $clock.Elapsed.TotalMilliseconds
  Start-Sleep $Settle
  $tree = @(Tree $p.Id); $count = $tree.Count
  $ws += ($tree | Measure-Object WorkingSet64 -Sum).Sum / 1MB; $private += ($tree | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB
  [void][Win]::PostMessageW([Win]::Of($p.Id), 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
  if (-not $p.WaitForExit(5000)) { $tree | Stop-Process -Force -ErrorAction SilentlyContinue }
}
$mid = { param($v) [math]::Round((@($v | Sort-Object))[[math]::Floor(@($v).Count / 2)], 1) }
"first window : $(& $mid $times) ms  (first run $([math]::Round($times[0])) ms)"
"processes    : $count"
"working set  : $(& $mid $ws) MB (sum over processes; counts shared pages more than once)"
"private bytes: $(& $mid $private) MB"
"executable   : $('{0:N0}' -f (Get-Item $Exe).Length) bytes"
if ($Folder) { $f = Get-ChildItem $Folder -Recurse -File; "on disk      : $('{0:N0}' -f ($f | Measure-Object Length -Sum).Sum) bytes in $($f.Count) files" }
