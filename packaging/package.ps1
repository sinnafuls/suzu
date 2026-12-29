<#
.SYNOPSIS
Builds Suzu's installer into target\package.

.DESCRIPTION
powershell -ExecutionPolicy Bypass -File packaging\package.ps1
Needs Inno Setup 6.7: pass -Iscc, unpack it to target\tools\innosetup\app, or
install it in its usual place. Runs neither Suzu nor the installer.
#>
param([string]$Iscc)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$bin = Join-Path $root 'target\release'
$out = Join-Path $root 'target\package'

if (-not $Iscc) {
    $Iscc = "$root\target\tools\innosetup\app\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $Iscc) { throw 'Inno Setup 6 (ISCC.exe) was not found. Pass -Iscc.' }

$manifest = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
if ($manifest -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'Cargo.toml has no plain version.' }
$version = $Matches[1]

Push-Location $root
try {
    # From the root, where .cargo\config.toml links the C runtime in.
    cargo build --release --locked -p suzu-setup -p suzu-apo -p suzu-eq
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
} finally { Pop-Location }

& $Iscc "/DVersion=$version" "/DRoot=$root" "/DBin=$bin" "/DOutDir=$out" (Join-Path $PSScriptRoot 'suzu.iss')
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup failed' }

$setup = Join-Path $out "suzu-$version-setup.exe"
$hash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText((Join-Path $out 'SHA256SUMS.txt'), "$hash  suzu-$version-setup.exe`n")
'{0:N0} bytes  {1}' -f (Get-Item -LiteralPath $setup).Length, $setup
