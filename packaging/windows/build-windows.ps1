#Requires -Version 5.1
param(
    [string]$BinPath = "",
    [string]$OutDir = "",
    [string]$Arch = "x86_64"
)

$ErrorActionPreference = "Stop"
$Root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
if (-not $BinPath) { $BinPath = Join-Path $Root "target\release\evolutio.exe" }
if (-not $OutDir)  { $OutDir  = Join-Path $Root "dist" }

if (-not (Test-Path $BinPath)) {
    throw "Binary not found at $BinPath"
}

$CargoToml = Get-Content (Join-Path $Root "Cargo.toml") -Raw
if ($CargoToml -match '(?ms)\[workspace\.package\].*?version\s*=\s*"([^"]+)"') {
    $Version = $Matches[1]
} else {
    throw "Could not parse workspace version from Cargo.toml"
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# 1. Portable ZIP
$Stage = Join-Path ([System.IO.Path]::GetTempPath()) ("evolutio-win-" + [System.Guid]::NewGuid().ToString("N"))
$PortableDir = Join-Path $Stage "Evolutio"
New-Item -ItemType Directory -Force -Path $PortableDir | Out-Null

try {
    Copy-Item $BinPath (Join-Path $PortableDir "evolutio.exe")
    Copy-Item (Join-Path $Root "packaging\icons\evolutio.ico") (Join-Path $PortableDir "evolutio.ico")
    Copy-Item (Join-Path $Root "core\kernel\assets\fonts\OFL.txt") (Join-Path $PortableDir "FamiljenGrotesk-OFL.txt")
    Copy-Item (Join-Path $Root "THIRD-PARTY-LICENSES") (Join-Path $PortableDir "THIRD-PARTY-LICENSES")

    $ZipOut = Join-Path $OutDir "Evolutio-$Version-windows-$Arch-portable.zip"
    if (Test-Path $ZipOut) { Remove-Item $ZipOut -Force }
    Compress-Archive -Path $PortableDir -DestinationPath $ZipOut
    Write-Host "Built $ZipOut"

    # 2. Windows Installer via Inno Setup (iscc) if installed
    $Iscc = Get-Command iscc.exe -ErrorAction SilentlyContinue
    if (-not $Iscc -and (Test-Path "C:\Program Files (x86)\Inno Setup 6\ISCC.exe")) {
        $Iscc = Get-Item "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
    }
    if ($Iscc) {
        $IssPath = Join-Path $Root "packaging\windows\evolutio.iss"
        & $Iscc.FullName `
            "/DMyAppVersion=$Version" `
            "/DMyAppArch=$Arch" `
            "/DMySourceDir=$PortableDir" `
            "/DMyOutputDir=$OutDir" `
            $IssPath
        if ($LASTEXITCODE -ne 0) { throw "ISCC exited with $LASTEXITCODE" }
        Write-Host "Built installer in $OutDir"
    } else {
        Write-Warning "Inno Setup (ISCC.exe) not found; skipped installer and built portable zip only."
    }
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $Stage
}
