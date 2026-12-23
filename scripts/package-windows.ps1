param(
    [string]$Version = "",
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$OutputDir = ""
)
$ErrorActionPreference = "Stop"
$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if (-not $Version) {
    $Manifest = Get-Content (Join-Path $Root "Cargo.toml") -Raw
    $Version = [regex]::Match($Manifest, '(?m)^version = "([^"]+)"').Groups[1].Value
}
if (-not $OutputDir) { $OutputDir = Join-Path $Root "dist" }
$Package = "star-map-companion-$Version-windows-x64"
$Stage = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$StagePackage = Join-Path $Stage $Package
try {
    cargo build --locked --release --target $Target --manifest-path (Join-Path $Root "Cargo.toml")
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    New-Item -ItemType Directory -Force -Path $StagePackage | Out-Null
    Copy-Item (Join-Path $Root "target/$Target/release/star-map-companion.exe") (Join-Path $StagePackage "star-map-companion.exe")
    Copy-Item (Join-Path $Root "THIRD-PARTY-NOTICES.txt") (Join-Path $StagePackage "THIRD-PARTY-NOTICES.txt")
    Set-Content -Path (Join-Path $StagePackage "README.txt") -Encoding utf8 -Value @"
Star Map Companion (Windows)

Run star-map-companion.exe. The app runs in the system tray and opens the local companion page in your browser.
Use the tray menu's Quit command to close it.
"@
    New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
    $Archive = Join-Path $OutputDir "$Package.zip"
    if (Test-Path $Archive) { Remove-Item $Archive -Force }
    Compress-Archive -Path $StagePackage -DestinationPath $Archive
    Write-Output $Archive
} finally {
    if (Test-Path $Stage) { Remove-Item $Stage -Recurse -Force }
}
