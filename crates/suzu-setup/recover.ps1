# Gets sound back when Suzu's engine is in the way. Works without Suzu itself.
#
# Run it in PowerShell as administrator:
#   powershell -ExecutionPolicy Bypass -File "C:\Program Files\Suzu\recover.ps1"
#
# It takes the engine out of every output, puts back what connecting it changed,
# unregisters it, and restarts Windows Audio. Files and backups stay.
param(
    # For tests: another registry than this PC's.
    $Hive = $null,
    [string]$Backup = (Join-Path $PSScriptRoot 'backup'),
    # For tests: leave Windows Audio alone.
    [switch]$NoRestart
)
Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$clsid = '{E84FD9D9-D2BB-4827-B46B-E60ADD7E5A2E}'
$outputs = 'SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render'
$audio = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Audio'
$modeEffect = '{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6'
$effectsOff = '{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5'
$script:failed = $false

if ($null -eq $Hive) {
    $me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Write-Host 'Please run this in PowerShell as administrator. Nothing was changed.'
        exit 2
    }
    $Hive = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', 'Registry64')
}

# One part failing must not keep the others from running.
function Invoke-Part([string]$What, [scriptblock]$Do) {
    try { & $Do } catch {
        $script:failed = $true
        Write-Host "FAILED: $What. $($_.Exception.Message)"
    }
}

# Administrators may set values in an output's keys but not add keys, so this
# asks for no more than that.
function Open-ForValues([string]$Path) {
    $check = [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree
    $rights = [Security.AccessControl.RegistryRights]'SetValue, ReadKey'
    $Hive.OpenSubKey($Path, $check, $rights)
}

# What a number was: $null if the backup does not know, 'missing', or the number.
function Get-Before([string]$Name, [string]$Path, [string]$Value) {
    $file = Join-Path $Backup "$Name.reg"
    if (-not (Test-Path -LiteralPath $file)) { return $null }
    $here = $false
    foreach ($line in [IO.File]::ReadAllLines($file, [Text.Encoding]::Unicode)) {
        if ($line.StartsWith('[')) {
            $here = $line -eq "[HKEY_LOCAL_MACHINE\$Path]"
        } elseif ($here -and $line.StartsWith("`"$Value`"=", 'OrdinalIgnoreCase')) {
            $text = $line.Substring($Value.Length + 3)
            if ($text -match '^dword:([0-9a-f]{8})$') { return [Convert]::ToInt32($Matches[1], 16) }
            return $null
        }
    }
    'missing'
}

function Restore-Number([string]$Name, [string]$Path, [string]$Value) {
    $before = Get-Before $Name $Path $Value
    if ($null -eq $before) { return }
    $key = Open-ForValues $Path
    if ($null -eq $key) { return }
    try {
        $now = $key.GetValue($Value)
        if ($before -is [string]) {
            if ($null -ne $now) {
                $key.DeleteValue($Value)
                Write-Host "Removed $Value from $Path"
            }
        } elseif ($now -ne $before) {
            $key.SetValue($Value, $before, 'DWord')
            Write-Host "Set $Value back to $before in $Path"
        }
    } finally { $key.Close() }
}

Invoke-Part 'taking the engine out of the outputs' {
    $all = $Hive.OpenSubKey($outputs)
    if ($null -eq $all) { return }
    foreach ($guid in $all.GetSubKeyNames()) {
        Invoke-Part "output $guid" {
            $path = "$outputs\$guid\FxProperties"
            $read = $Hive.OpenSubKey($path)
            if ($null -eq $read) { return }
            $effect = $read.GetValue($modeEffect)
            $read.Close()
            if ($effect -eq $clsid) {
                $key = Open-ForValues $path
                try { $key.DeleteValue($modeEffect) } finally { $key.Close() }
                Write-Host "Took the engine out of output $guid"
            }
            Restore-Number $guid $path $effectsOff
            Restore-Number $guid "$outputs\$guid\Properties" $effectsOff
        }
    }
    $all.Close()
}

Invoke-Part 'the setting for unsigned effects' {
    if ($null -ne $Hive.OpenSubKey('SOFTWARE\EqualizerAPO')) {
        Write-Host 'Left DisableProtectedAudioDG alone: Equalizer APO needs it.'
    } elseif (-not (Test-Path -LiteralPath (Join-Path $Backup 'Audio.reg'))) {
        Write-Host 'Left DisableProtectedAudioDG alone: there is no backup that says what it was.'
    } else {
        Restore-Number 'Audio' $audio 'DisableProtectedAudioDG'
    }
}

Invoke-Part 'unregistering the engine' {
    foreach ($path in "SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\$clsid", "SOFTWARE\Classes\CLSID\$clsid") {
        if ($null -ne $Hive.OpenSubKey($path)) {
            $Hive.DeleteSubKeyTree($path)
            Write-Host "Removed $path"
        }
    }
}

if (-not $NoRestart) {
    Invoke-Part 'restarting Windows Audio' {
        $dependents = @(Get-Service Audiosrv -DependentServices | Where-Object Status -eq 'Running')
        try { Stop-Service Audiosrv -Force } finally {
            Start-Service Audiosrv
            foreach ($service in $dependents) { Start-Service $service.Name }
        }
        Write-Host 'Restarted Windows Audio'
    }
}

if ($script:failed) {
    Write-Host 'Some of it failed. If there is still no sound, restart the PC and run this again.'
    exit 1
}
Write-Host 'Done.'
exit 0
