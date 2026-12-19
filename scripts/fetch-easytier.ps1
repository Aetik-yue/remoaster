# Downloads EasyTier v2.6.4 Windows x86_64 sidecar binaries (no-tun mode only requires easytier-core.exe + Packet.dll).
param(
    [string]$Version = "v2.6.4"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$DestDir = Join-Path $RepoRoot "apps\remoaster-app\src-tauri\resources\easytier"
New-Item -ItemType Directory -Force -Path $DestDir | Out-Null

$ZipUrl = "https://github.com/EasyTier/EasyTier/releases/download/$Version/easytier-windows-x86_64-$Version.zip"
$TmpRoot = Join-Path $env:TEMP ("remoaster-easytier-" + [guid]::NewGuid().ToString("N"))
$ZipPath = Join-Path $TmpRoot "easytier.zip"

try {
    New-Item -ItemType Directory -Force -Path $TmpRoot | Out-Null
    Write-Host "Downloading $ZipUrl ..."
    Invoke-WebRequest -Uri $ZipUrl -OutFile $ZipPath
    Expand-Archive -Path $ZipPath -DestinationPath $TmpRoot -Force

    $Core = Get-ChildItem -Recurse -Filter "easytier-core.exe" $TmpRoot | Select-Object -First 1
    $Packet = Get-ChildItem -Recurse -Filter "Packet.dll" $TmpRoot | Select-Object -First 1
    if (-not $Core -or -not $Packet) {
        throw "easytier-core.exe or Packet.dll not found in downloaded archive."
    }

    Copy-Item $Core.FullName (Join-Path $DestDir "easytier-core.exe") -Force
    Copy-Item $Packet.FullName (Join-Path $DestDir "Packet.dll") -Force

    $LicenseUrl = "https://raw.githubusercontent.com/EasyTier/EasyTier/$Version/LICENSE"
    Invoke-WebRequest -Uri $LicenseUrl -OutFile (Join-Path $DestDir "LICENSE-EasyTier.txt")
    Write-Host "Staged EasyTier $Version into $DestDir"
} finally {
    if (Test-Path $TmpRoot) {
        Remove-Item -Recurse -Force $TmpRoot -ErrorAction SilentlyContinue
    }
}
