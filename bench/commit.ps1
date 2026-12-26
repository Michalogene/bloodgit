# Times "bgit commit" alone, alternating between builds. One file is staged each time; every commit is checked and undone.
#   commit.ps1 -Repo <disposable repo> -Bin <folder>[,<folder>...] [-Runs 9]
param([string]$Repo, [string[]]$Bin = "$PSScriptRoot\..\target\release", [int]$Runs = 9)
$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path $Repo).Path; $Bin = $Bin | ForEach-Object { (Resolve-Path $_).Path }
$cfg = "$PSScriptRoot\data\settings\gitconfig"; New-Item -ItemType Directory -Force (Split-Path $cfg) | Out-Null
[IO.File]::WriteAllText($cfg, "[user]`n name=Bench`n email=bench@example.invalid`n"); $env:GIT_CONFIG_NOSYSTEM = '1'; $env:GIT_CONFIG_GLOBAL = $cfg
$file = @(git -C $Repo diff --name-only --diff-filter=M)[0]; if (-not $file) { throw 'The repository needs a modified file.' }
$head = git -C $Repo rev-parse HEAD; $t = @{}; $Bin | ForEach-Object { $t[$_] = @() }
for ($i = 0; $i -le $Runs; $i++) { foreach ($b in $Bin) {
  git -C $Repo add $file; [void](git -C $Repo status --short)
  $ms = (Measure-Command { & "$b\bgit.exe" -C $Repo commit -m 'Bench commit' | Out-Null }).TotalMilliseconds
  if ((git -C $Repo rev-parse 'HEAD~1') -ne $head) { throw 'The commit was not made.' }
  git -C $Repo reset -q $head; if ($i) { $t[$b] += $ms }   # the first round only warms up
} }
foreach ($b in $Bin) { $s = @($t[$b] | Sort-Object); '{0}: {1:0} ms ({2:0}-{3:0}), {4} runs' -f (Split-Path $b -Leaf), $s[[math]::Floor($s.Count / 2)], $s[0], $s[-1], $s.Count }
