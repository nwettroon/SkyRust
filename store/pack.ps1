# Builds the package for the Microsoft Store. Microsoft signs it after the review, so nobody gets a warning.
# Name, Publisher and PublisherName stand in Partner Center: your app > Product management > Product identity.
param(
    [Parameter(Mandatory)][string]$Name,
    [Parameter(Mandatory)][string]$Publisher,
    [Parameter(Mandatory)][string]$PublisherName,
    [string]$Display = 'SkyRust',
    [string]$Version = '1.0.0.0'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$exe = Join-Path $root 'target\release\skyrust.exe'
if (-not (Test-Path $exe)) { throw 'Build first: cargo build --release' }
$tool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" | Sort-Object FullName | Select-Object -Last 1
if (-not $tool) { throw 'The Windows SDK is missing (makeappx.exe).' }
$work = Join-Path ([IO.Path]::GetTempPath()) "skyrust_msix_$PID"
New-Item -ItemType Directory -Force $work | Out-Null
try {
    Copy-Item $exe, (Join-Path $root 'dist\SkyRust-Portable\config.toml') $work
    Copy-Item (Join-Path $PSScriptRoot '*.png') $work
    $x = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'AppxManifest.xml'))
    $fill = @{ '@NAME@' = $Name; '@PUBLISHER@' = $Publisher; '@PUBLISHERNAME@' = $PublisherName; '@DISPLAY@' = $Display; '@VERSION@' = $Version }
    foreach ($k in $fill.Keys) { $x = $x.Replace($k, [Security.SecurityElement]::Escape($fill[$k])) }
    [IO.File]::WriteAllText((Join-Path $work 'AppxManifest.xml'), $x)
    $out = Join-Path $root 'dist\SkyRust.msix'
    & $tool.FullName pack /o /d $work /p $out | Select-Object -Last 2
    if ($LASTEXITCODE -ne 0) { throw 'makeappx failed' }
    "Ready: $out"
} finally { Remove-Item $work -Recurse -Force }
