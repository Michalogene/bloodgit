# Builds the portable release: dist\BloodGit-<version>-win-x64.zip and its SHA-256.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot; Push-Location $root
try {
  # Keep this computer's folder names, and so the user name, out of the published executables.
  $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
  $env:CARGO_ENCODED_RUSTFLAGS = @('-C', 'target-feature=+crt-static', "--remap-path-prefix=$cargoHome=cargo", "--remap-path-prefix=$root=bloodgit") -join [char]0x1f
  cargo build --release --locked --offline; if ($LASTEXITCODE) { throw 'build failed' }
  foreach ($exe in 'bloodgit', 'bgit') {
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes("$root\target\release\$exe.exe"))
    if ($text -match [regex]::Escape($env:USERPROFILE)) { throw "$exe.exe contains a personal path" }
  }
  $version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
  $name = "BloodGit-$version-win-x64"; $out = "dist\$name"
  New-Item -ItemType Directory -Force $out | Out-Null
  Copy-Item target\release\bloodgit.exe, target\release\bgit.exe, README.md, LICENSE, THIRD-PARTY.md $out -Force
  New-Item -ItemType Directory -Force $out\docs | Out-Null; Copy-Item docs\ARCHITECTURE.md, docs\BENCHMARKS.md, docs\changes-dark.png $out\docs -Force
  Compress-Archive $out "$out.zip" -Force -CompressionLevel Optimal
  $hash = (Get-FileHash "$out.zip" -Algorithm SHA256).Hash.ToLower()
  [IO.File]::WriteAllText("$root\$out.zip.sha256", "$hash  $name.zip`n")
  Get-ChildItem $out, "$out.zip" | ForEach-Object { '{0,10:N0}  {1}' -f $_.Length, $_.Name }; "sha256 $hash"
} finally { Pop-Location; $env:CARGO_ENCODED_RUSTFLAGS = $null }
