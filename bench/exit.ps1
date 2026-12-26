# Closes BloodGit at awkward moments while it is starting Git, then counts git.exe processes it left behind.
#   exit.ps1 -Repo <repo> [-Exe <bloodgit.exe>] [-Runs 60] [-Kill]   (-Kill ends the app by force, which nothing in the app can guard against)
param([string]$Repo, [string]$Exe = "$PSScriptRoot\..\target\release\bloodgit.exe", [int]$Runs = 60, [switch]$Kill)
$ErrorActionPreference = 'Stop'; . $PSScriptRoot\screen.ps1
$Repo = (Resolve-Path $Repo).Path; $Exe = (Resolve-Path $Exe).Path
$env:BLOODGIT_SETTINGS_DIR = "$PSScriptRoot\data\settings"; $env:GIT_CONFIG_NOSYSTEM = '1'; $env:GIT_CONFIG_GLOBAL = 'NUL'
New-Item -ItemType Directory -Force $env:BLOODGIT_SETTINGS_DIR | Out-Null
$ids = @(); $forced = 0
for ($i = 0; $i -lt $Runs; $i++) {
  $p = Start-Process $Exe "`"$Repo`"" -PassThru; $ids += $p.Id
  while (($h = [Screen]::Of($p.Id)) -eq [IntPtr]::Zero) { Start-Sleep -m 1 }
  [void][Screen]::PostMessageW($h, 0x111, [IntPtr]103, [IntPtr]0); [Threading.Thread]::Sleep((Get-Random -Maximum 250))
  if ($Kill) { $p.Kill() } else { [void][Screen]::PostMessageW($h, 0x10, [IntPtr]0, [IntPtr]0) }
  if (-not $p.WaitForExit(5000)) { $forced++; $p.Kill() }
}
Start-Sleep 2
$left = @(Get-CimInstance Win32_Process -Filter "Name='git.exe'" | Where-Object { $_.ParentProcessId -in $ids -and $_.CommandLine -match 'core.fsmonitor|rev-parse' })
"$Runs launches: $($left.Count) git.exe left behind, $forced did not close"
$left | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }   # only children of the windows started above
