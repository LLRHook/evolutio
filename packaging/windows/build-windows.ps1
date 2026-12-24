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

# A player's computer may not have the Visual C++ runtime; the game must not need it.
$BinText = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes((Resolve-Path $BinPath).Path))
if ($BinText -match '(?i)VCRUNTIME140') {
    throw "$BinPath needs VCRUNTIME140.dll, which a fresh Windows does not have"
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
    Copy-Item (Join-Path $Root "LICENSE") (Join-Path $PortableDir "LICENSE")
    Copy-Item (Join-Path $Root "THIRD-PARTY-LICENSES") (Join-Path $PortableDir "THIRD-PARTY-LICENSES")

    $ZipOut = Join-Path $OutDir "Evolutio-$Version-windows-$Arch-portable.zip"
    if (Test-Path $ZipOut) { Remove-Item $ZipOut -Force }
    Compress-Archive -Path $PortableDir -DestinationPath $ZipOut
    Write-Host "Built $ZipOut"

    # 2. Windows Installer via Inno Setup (ISCC.exe) — required for release builds.
    $IsccPath = $null
    $IsccCmd = Get-Command iscc.exe -ErrorAction SilentlyContinue
    if ($IsccCmd -and $IsccCmd.Source) {
        $IsccPath = $IsccCmd.Source
    } elseif (Test-Path "C:\Program Files (x86)\Inno Setup 6\ISCC.exe") {
        $IsccPath = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
    }
    if (-not $IsccPath) {
        throw "Inno Setup (ISCC.exe) was not found on PATH or in C:\Program Files (x86)\Inno Setup 6\ISCC.exe."
    }

    $IssPath = Join-Path $Root "packaging\windows\evolutio.iss"
    & $IsccPath `
        "/DMyAppVersion=$Version" `
        "/DMyAppArch=$Arch" `
        "/DMySourceDir=$PortableDir" `
        "/DMyOutputDir=$OutDir" `
        $IssPath
    if ($LASTEXITCODE -ne 0) { throw "ISCC exited with $LASTEXITCODE" }

    $SetupOut = Join-Path $OutDir "Evolutio-$Version-windows-$Arch-setup.exe"
    if (-not (Test-Path $SetupOut)) {
        throw "Expected installer was not created at $SetupOut"
    }
    Write-Host "Built $SetupOut"
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $Stage
}
