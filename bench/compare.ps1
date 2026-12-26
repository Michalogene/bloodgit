# Compares BloodGit with an installed GitHub Desktop on one disposable repository, as a person sees it:
# mouse clicks go to both windows and the clock stops when the picture stops changing. About 25 s per run and app.
#   compare.ps1 -Repo <repo> -Label <name> [-Row <n> -DesktopRow <n>] [-Runs 5] [-Previous <older bloodgit.exe, to rotate in as well>]
# The repository needs local changes, no remote, and exactly two branches: main and topic. It is committed to and reset.
# Each run waits until the pointer has been still for 10 s and other programs are quiet. A run during which someone
# used the PC is thrown away and repeated; nothing else is.
# GitHub Desktop runs with its own profile and Git configuration under bench\data, where the repository was added once.
param([string]$Repo, [string]$Label, [int]$Row = 2, [int]$DesktopRow = 5, [int]$Runs = 5, [int]$Start = 8000, [int]$SwitchFor = 4500,
  [string]$Desktop = "$env:LOCALAPPDATA\GitHubDesktop\app-4.0.1\GitHubDesktop.exe", [string]$BloodGit = "$PSScriptRoot\..\target\release\bloodgit.exe", [string]$Previous, [int]$MaxLoad = 25, [int]$GiveUpMinutes = 50)
$ErrorActionPreference = 'Stop'
. $PSScriptRoot\screen.ps1; . $PSScriptRoot\..\tools\ui.ps1
$Repo = (Resolve-Path $Repo).Path; $BloodGit = (Resolve-Path $BloodGit).Path; $apps = @('BloodGit', 'Desktop'); if ($Previous) { $Previous = (Resolve-Path $Previous).Path; $apps = @('BloodGit', 'Previous', 'Desktop') }; $data = "$PSScriptRoot\data\desktop"
$env:HOME = "$data\home"; $env:GIT_CONFIG_GLOBAL = "$data\home\.gitconfig"; $env:GIT_CONFIG_NOSYSTEM = '1'; $env:BLOODGIT_SETTINGS_DIR = "$data\bg"
New-Item -ItemType Directory -Force "$data\bg" | Out-Null
[IO.File]::WriteAllText("$data\bg\bloodgit-settings.txt", "theme=dark`nwindow=100,60,1202,828`n")
$profileArg = "--user-data-dir=`"$data\profile`""; $list = 490; $view = 700   # pixels: above the commit box; above status messages
function Start-App($exe, $arguments) { $i = New-Object Diagnostics.ProcessStartInfo $exe, $arguments; $i.UseShellExecute = $false; $i.RedirectStandardOutput = $true; [Diagnostics.Process]::Start($i) }
function Stop-App($p) { [void][Screen]::PostMessageW([Screen]::Of($p.Id), 0x10, 0, 0); if (-not $p.WaitForExit(8000)) { Tree $p.Id | Stop-Process -Force -ErrorAction SilentlyContinue }; Start-Sleep 1 }
function Tree($id) { $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId; $ids = @($id); $i = 0
  while ($i -lt $ids.Count) { $ids += @($all | Where-Object { $_.ParentProcessId -eq $ids[$i] -and $_.ProcessId -notin $ids } | ForEach-Object { [int]$_.ProcessId }); $i++ }
  $ids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue } }
function Click($x, $y, $ms, $bottom = 9999) { if (Disturbed) { throw 'disturbed' }; $c = [Diagnostics.Stopwatch]::StartNew(); [Screen]::Click($h, $x, $y); $r = [Screen]::Record($c, $p.Id, $ms, $bottom); $script:steps += "$app click $x,$y : $($r.Steps)"; $r.Settled }
$waiting = [Diagnostics.Stopwatch]::StartNew(); $thrown = 0; [Quiet]::StayAwake()
function Wait-Quiet { while ($true) { if ([Quiet]::Idle() -ge 10) { $l = [Quiet]::Load(3000); if ($l -le $MaxLoad) { return $l } }; if ($waiting.Elapsed.TotalMinutes -gt $GiveUpMinutes) { throw 'The PC was never quiet for long enough.' }; Start-Sleep 5 } }
function Disturbed { [Quiet]::Idle() -lt $run.Elapsed.TotalSeconds }
function Reset { git -C $Repo checkout -q main; if ((git -C $Repo log -1 --format=%s) -eq 'Bench commit') { git -C $Repo reset -q HEAD~1 }; [void](git -C $Repo status --short) }
Reset; $rows = @(); $steps = @()
$p = Start-App $Desktop "$profileArg --cli-open=`"$Repo`""; Start-Sleep 10; Stop-App $p   # makes it the repository shown at start
for ($n = 1; $n -le $Runs; $n++) { foreach ($app in $apps) { $again = $true; while ($again) { $load = Wait-Quiet; $run = [Diagnostics.Stopwatch]::StartNew(); $p = $null; $kept = $steps; try {
  Reset; Start-Sleep 1; $bg = $app -ne 'Desktop'
  $c = [Diagnostics.Stopwatch]::StartNew(); $p = if ($bg) { Start-App $(if ($app -eq 'Previous') { $Previous } else { $BloodGit }) "`"$Repo`"" } else { Start-App $Desktop $profileArg }
  $r = [Screen]::Record($c, $p.Id, $Start, $list); $h = [Screen]::Of($p.Id); $steps += "$app start : $($r.Steps)"
  $seen = [Screen]::Seen($h); $tree = @(Tree $p.Id); $o = [ordered]@{ App = $app; Load = $load; SeenAtStart = $seen; Window = $r.Window; Ready = $r.Settled; Processes = $tree.Count
    Private = ($tree | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB; WorkingSet = ($tree | Measure-Object WorkingSet64 -Sum).Sum / 1MB }
  [Screen]::Size($h, 1202, 828); Start-Sleep -m 700
  if ($bg) { $o.Diff = Click 99 (105 + 28 * $Row) 2000 $list } else { $o.Diff = Click 100 (151 + 29.1 * $DesktopRow) 2000 $list }
  if ($bg) { $o.History = Click 248 66 3000 $view; [Screen]::Click($h, 80, 66) } else { $o.History = Click 187 93 3000 $view; [Screen]::Click($h, 60, 93) }
  Start-Sleep 1
  if ($bg) { [Ui]::Text($h, 0, 'Bench commit') } else { [Screen]::Click($h, 136, 433); Start-Sleep -m 300; [Screen]::Type($h, 'Bench commit') }
  Start-Sleep -m 700; [Ui]::Shot($h, "$data\$Label-$app-commit.png"); $o.Commit = if ($bg) { Click 158 636 4500 $list } else { Click 124 596 4500 $list }
  $o.CommitDone = (git -C $Repo log -1 --format=%s) -eq 'Bench commit'
  if ($bg) { [Screen]::Click($h, 248, 66); Start-Sleep 1; [Screen]::Click($h, 168, 24); Start-Sleep 1; $o.Switch = Click 173 161 $SwitchFor $view }
  else { [Screen]::Click($h, 187, 93); Start-Sleep 1; [Screen]::Click($h, 360, 52); Start-Sleep 1; $o.Switch = Click 302 228 $SwitchFor $view }
  $o.Seen = [Screen]::Seen($h); $o.SwitchDone = (git -C $Repo rev-parse --abbrev-ref HEAD) -eq 'topic'; [Ui]::Shot($h, "$data\$Label-$app.png")
  $tree = @(Tree $p.Id); $o.PrivateAfter = ($tree | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB
  if (Disturbed) { throw 'disturbed' }; Stop-App $p; $rows += [pscustomobject]$o; $again = $false
  } catch { if (-not (Disturbed)) { throw }; $thrown++; $steps = $kept; if ($p -and -not $p.HasExited) { Tree $p.Id | Stop-Process -Force -ErrorAction SilentlyContinue }; Start-Sleep 1 } } } }
Reset
$rows | Export-Csv "$data\$Label.csv" -NoTypeInformation; $steps | Set-Content "$data\$Label-steps.txt"
function Mid($v) { [math]::Round(@($v | Sort-Object)[[math]::Floor(@($v).Count / 2)]) }
foreach ($m in 'Window', 'Ready', 'Diff', 'History', 'Commit', 'Switch', 'Processes', 'Private', 'WorkingSet', 'PrivateAfter') {
  $t = foreach ($a in $apps) { $v = @($rows | Where-Object App -eq $a | ForEach-Object { [double]$_.$m }); '{0} {1,6} ({2}-{3})' -f $a, (Mid $v), [math]::Round(($v | Measure-Object -Minimum).Minimum), [math]::Round(($v | Measure-Object -Maximum).Maximum) }
  '{0,-12} {1}' -f $m, ($t -join '    ') }
"checks: commits $(@($rows | Where-Object CommitDone).Count)/$($rows.Count), switches $(@($rows | Where-Object SwitchDone).Count)/$($rows.Count), uncovered $(@($rows | Where-Object { $_.Seen -in 'front', '5/5' -and $_.SeenAtStart -in 'front', '5/5' }).Count)/$($rows.Count), thrown away because the PC was in use $thrown"
