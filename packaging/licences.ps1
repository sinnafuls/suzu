<#
.SYNOPSIS
Writes THIRD-PARTY.txt: the licences of everything built into Suzu.

.DESCRIPTION
Run from anywhere after changing a dependency:
powershell -ExecutionPolicy Bypass -File packaging\licences.ps1
Reads Cargo's own copies of the crates.
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    # Only what ends up in the programs: no build or test tools.
    $lines = cargo tree --workspace -e normal --prefix none --locked --target x86_64-pc-windows-msvc -f '{p}'
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
    $used = @{}
    foreach ($line in $lines) { if ($line -match '^(\S+) v(\S+)') { $used["$($Matches[1]) $($Matches[2])"] = $true } }
    $metadata = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
} finally { Pop-Location }

$texts = [ordered]@{}
$without = @()
$packages = @($metadata.packages | Where-Object { $_.source -and $used["$($_.name) $($_.version)"] } | Sort-Object name, version)
foreach ($package in $packages) {
    $folder = Split-Path $package.manifest_path -Parent
    $files = @(Get-ChildItem -LiteralPath $folder -Recurse -File | Sort-Object FullName | Where-Object {
        $_.Name -match '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|OFL|UFL)' -and $_.Extension -notin '.rs', '.toml' })
    $name = "$($package.name) $($package.version) ($($package.license))"
    if (-not $files) { $without += "$name`n    $($package.repository)"; continue }
    foreach ($file in $files) {
        $text = ([IO.File]::ReadAllText($file.FullName) -replace "`r", '').Trim()
        # The same text is written once, with every crate it belongs to.
        if (-not $texts.Contains($text)) { $texts[$text] = @() }
        if ($texts[$text] -notcontains $name) { $texts[$text] += $name }
    }
}

$line = '=' * 78
$out = @(
    'Suzu contains the work of others. Thank you to all of them.', '',
    'AutoEq by Jaakko Pasanen (MIT) supplies the presets in "Find an EQ". They are',
    'downloaded when asked for and are not part of Suzu:',
    'https://github.com/jaakkopasanen/AutoEq', '',
    'Where a crate offers a choice, Suzu uses it under Apache-2.0 or MIT, never the GPL.', '',
    $line, 'Hanken Grotesk (OFL-1.1)', $line, '',
    [IO.File]::ReadAllText((Join-Path $root 'assets\fonts\OFL.txt')).Trim(), ''
)
foreach ($text in $texts.Keys) { $out += $line; $out += $texts[$text]; $out += $line, '', $text, '' }
if ($without) {
    $out += $line, 'These crates name their licence but carry no copy of its text. Suzu uses them', 'under Apache-2.0, or BSL-1.0 where that is the only one. Both texts are above.', $line, ''
    $out += $without
}
$path = Join-Path $root 'THIRD-PARTY.txt'
[IO.File]::WriteAllText($path, (($out -join "`n") -replace "`r", '') + "`n")
"$($packages.Count) crates, $($texts.Count) texts, $($without.Count) without a text"
$without
