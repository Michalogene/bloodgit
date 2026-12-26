# Walks one BloodGit window through its main screens on a disposable repository and saves pictures.
param([string]$Exe, [string]$Demo, [string]$Theme = 'dark')
$ErrorActionPreference = 'Stop'
. $PSScriptRoot\ui.ps1
$env:BLOODGIT_SETTINGS_DIR = "$Demo\settings-$Theme"; $env:GIT_CONFIG_GLOBAL = "$Demo\gitconfig"; $env:GIT_CONFIG_NOSYSTEM = '1'
New-Item -ItemType Directory -Force $env:BLOODGIT_SETTINGS_DIR | Out-Null
[IO.File]::WriteAllText("$Demo\gitconfig", "[user]`n name=Ada Moreau`n email=ada@example.invalid`n")
[IO.File]::WriteAllText("$($env:BLOODGIT_SETTINGS_DIR)\bloodgit-settings.txt", "theme=$Theme`n")
$p = Start-Process $Exe -ArgumentList "`"$Demo\ember`"" -PassThru
for ($i = 0; $i -lt 100 -and $p.MainWindowTitle -notmatch 'change'; $i++) { Start-Sleep -m 50; $p.Refresh() }
$h = $p.MainWindowHandle; $n = 0; $files = @()
function Snap($name, $wait = 350) { Start-Sleep -m $wait; $f = "$Demo\$Theme-$name.png"; [Ui]::Shot($h, $f); $script:files += $f }
[Ui]::Click($h, 100, 205); Start-Sleep -m 350; [Ui]::Drag($h, 800, 285, 345); [Ui]::Text($h, 0, 'Evict one entry at a time'); Snap 'changes'
[Ui]::Cmd($h, 110); Snap 'discard'; [Ui]::Cmd($h, 118)
[Ui]::Cmd($h, 105); Snap 'branches'; [Ui]::Key($h, 27)
[Ui]::Cmd($h, 103); Start-Sleep -m 400; [Ui]::Click($h, 100, 345); Snap 'history'
[Ui]::Cmd($h, 114); Snap 'help'; [Ui]::Key($h, 27)
[Ui]::Cmd($h, 102); [Ui]::Cmd($h, 104); Snap 'repos'; [Ui]::Key($h, 27)
Sheet $files "$Demo\sheet-$Theme.png"
$p.Refresh(); "alive=$(-not $p.HasExited) ws=$([int]($p.WorkingSet64/1MB)) private=$([int]($p.PrivateMemorySize64/1MB))"
[void]$p.CloseMainWindow(); if (-not $p.WaitForExit(3000)) { 'did not close'; $p.Kill() }
