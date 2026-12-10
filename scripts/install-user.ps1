param(
    [switch]$EnableAutostart
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$releaseDir = Join-Path $repoRoot "target\release"
$installBin = Join-Path $env:LOCALAPPDATA "LifeOS\bin"
$dbPath = Join-Path $env:LOCALAPPDATA "LifeOS\lifeos.db"

$bins = @("lifeos.exe", "lifeos-agent.exe", "lifeos-native-host.exe")
foreach ($b in $bins) {
    $src = Join-Path $releaseDir $b
    if (-not (Test-Path $src)) {
        throw "Missing release binary $src. Run 'cargo build --release' first."
    }
}

$installedCli = Join-Path $installBin "lifeos.exe"
if (Test-Path $installedCli) {
    Write-Host "Stopping running LifeOS agent (if active)..."
    & $installedCli stop 2>$null | Out-Null
    Start-Sleep -Milliseconds 400
}
Get-Process -Name "lifeos-agent" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

if (Test-Path $dbPath) {
    $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
    $bakPath = "$dbPath.pre_install_$stamp.bak"
    Write-Host "Backing up existing database before update -> $bakPath"
    if (Test-Path $installedCli) {
        & $installedCli start 2>$null | Out-Null
        & $installedCli backup $bakPath
        & $installedCli stop 2>$null | Out-Null
        Start-Sleep -Milliseconds 300
    } else {
        Copy-Item $dbPath $bakPath -Force
    }
}

New-Item -ItemType Directory -Path $installBin -Force | Out-Null
foreach ($b in $bins) {
    Copy-Item (Join-Path $releaseDir $b) (Join-Path $installBin $b) -Force
}

Write-Host "Installed LifeOS binaries to $installBin"

if ($EnableAutostart) {
    & (Join-Path $installBin "lifeos.exe") autostart enable
}

Write-Host "Install complete. Start with: & '$installedCli' start"
