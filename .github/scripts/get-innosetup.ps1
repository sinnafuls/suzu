# Unpacks a pinned Inno Setup into target\tools, where package.ps1 looks for it.
# To update it, change the version and the hash together.
$ErrorActionPreference = 'Stop'
$url = 'https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-6.7.4.exe'
$sha256 = 'a549929319f9120716677c685535ca4671e4b937b5fdc87e2585f32d8eb30e8c'
$into = Join-Path (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent) 'target\tools\innosetup'
New-Item -ItemType Directory -Force $into | Out-Null
$archive = Join-Path $into 'innosetup.exe'
Invoke-WebRequest -Uri $url -OutFile $archive
$hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
if ($hash -ne $sha256) { throw "Inno Setup has the wrong SHA-256: $hash" }
# Portable mode: nothing is registered.
$arguments = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', '/PORTABLE=1', "/DIR=`"$into\app`""
$setup = Start-Process -FilePath $archive -ArgumentList $arguments -Wait -PassThru
if ($setup.ExitCode -ne 0) { throw 'could not unpack Inno Setup' }
