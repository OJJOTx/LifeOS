param(
    [switch]$EnableAutostart
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$releaseDir = Join-Path $repoRoot "target\release"
$installDir = Join-Path $env:LOCALAPPDATA "LifeOS"
$installBin = Join-Path $installDir "bin"
$stagingBin = Join-Path $installDir "bin.staging"
$rollbackBin = Join-Path $installDir "bin.rollback"
$dbPath = Join-Path $installDir "lifeos.db"

$bins = @("lifeos.exe", "lifeos-agent.exe", "lifeos-native-host.exe")
foreach ($b in $bins) {
    $src = Join-Path $releaseDir $b
    if (-not (Test-Path $src)) {
        throw "Missing release binary $src. Run 'cargo build --release' first."
    }
    $len = (Get-Item $src).Length
    if ($len -lt 4096) {
        throw "Release binary $src appears corrupt or truncated ($len bytes)."
    }
}

$installedCli = Join-Path $installBin "lifeos.exe"
$installedAgent = Join-Path $installBin "lifeos-agent.exe"

function Wait-InstalledAgentExit {
    param([string]$AgentPath, [int]$TimeoutSeconds = 10)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        $procs = Get-Process -Name "lifeos-agent" -ErrorAction SilentlyContinue | Where-Object {
            try { $_.Path -and ($_.Path.Equals($AgentPath, [System.StringComparison]::OrdinalIgnoreCase)) } catch { $false }
        }
        if (-not $procs) {
            return $true
        }
        Start-Sleep -Milliseconds 250
    }
    return $false
}

# 1. If a previous database exists, perform a confirmed SQLite online backup BEFORE stopping/upgrading.
if (Test-Path $dbPath) {
    $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
    $bakPath = "$dbPath.pre_install_$stamp.bak"
    if (Test-Path $installedCli) {
        Write-Host "Running verified SQLite online backup -> $bakPath"
        $statusOk = $false
        try {
            & $installedCli status 2>$null | Out-Null
            if ($LASTEXITCODE -eq 0) { $statusOk = $true }
        } catch {}
        if (-not $statusOk) {
            & $installedCli start 2>$null | Out-Null
            Start-Sleep -Milliseconds 500
        }
        & $installedCli backup $bakPath
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path $bakPath)) {
            throw "Verified online SQLite backup failed; aborting upgrade without modifying binaries or data."
        }
    } else {
        $walPath = "$dbPath-wal"
        $shmPath = "$dbPath-shm"
        if ((Test-Path $walPath) -or (Test-Path $shmPath)) {
            throw "Refusing to copy live WAL database ($dbPath) without lifeos.exe online backup. Stop the active agent cleanly first."
        }
        Copy-Item $dbPath $bakPath -Force
    }
}

# 2. Gracefully stop the installed agent via IPC (preserves original wallpaper & closes WAL cleanly).
if (Test-Path $installedCli) {
    Write-Host "Stopping running LifeOS agent gracefully..."
    & $installedCli stop 2>$null | Out-Null
    if (-not (Wait-InstalledAgentExit -AgentPath $installedAgent -TimeoutSeconds 12)) {
        throw "Installed lifeos-agent.exe ($installedAgent) did not stop cleanly within 12s. Refusing to force-kill; close it manually and retry."
    }
}

# 3. Stage new binaries and verify SHA-256 hashes before atomic swap with rollback support.
if (Test-Path $stagingBin) { Remove-Item $stagingBin -Recurse -Force }
New-Item -ItemType Directory -Path $stagingBin -Force | Out-Null
$manifest = @{}
foreach ($b in $bins) {
    $src = Join-Path $releaseDir $b
    $dst = Join-Path $stagingBin $b
    Copy-Item $src $dst -Force
    $srcHash = (Get-FileHash -Algorithm SHA256 $src).Hash
    $dstHash = (Get-FileHash -Algorithm SHA256 $dst).Hash
    if ($srcHash -ne $dstHash) {
        Remove-Item $stagingBin -Recurse -Force
        throw "SHA-256 verification failed staging $b"
    }
    $manifest[$b] = $dstHash
}

if (Test-Path $rollbackBin) { Remove-Item $rollbackBin -Recurse -Force }
try {
    if (Test-Path $installBin) {
        Move-Item $installBin $rollbackBin -Force
    }
    Move-Item $stagingBin $installBin -Force
    $manifest | ConvertTo-Json | Set-Content -Path (Join-Path $installBin "sha256-manifest.json") -Encoding UTF8
    if (Test-Path $rollbackBin) {
        Remove-Item $rollbackBin -Recurse -Force
    }
} catch {
    Write-Warning "Install swap failed ($_); rolling back previous binaries."
    if (Test-Path $installBin) { Remove-Item $installBin -Recurse -Force -ErrorAction SilentlyContinue }
    if (Test-Path $rollbackBin) { Move-Item $rollbackBin $installBin -Force -ErrorAction SilentlyContinue }
    throw
}

Write-Host "Installed verified LifeOS binaries to $installBin (unsigned local per-user build)."

if ($EnableAutostart) {
    & (Join-Path $installBin "lifeos.exe") autostart enable
}

Write-Host "Install complete. Start with: & '$installedCli' start"
