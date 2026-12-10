param(
    [switch]$DeleteData
)

$ErrorActionPreference = "Stop"

$installDir = Join-Path $env:LOCALAPPDATA "LifeOS"
$installBin = Join-Path $installDir "bin"
$cliExe = Join-Path $installBin "lifeos.exe"
$agentExe = Join-Path $installBin "lifeos-agent.exe"
$repoCli = Join-Path (Split-Path -Parent $PSScriptRoot) "target\release\lifeos.exe"

$activeCli = $null
if (Test-Path $cliExe) {
    $activeCli = $cliExe
} elseif (Test-Path $repoCli) {
    $activeCli = $repoCli
}

if ($activeCli) {
    Write-Host "Restoring owned desktop wallpaper (if enabled) and stopping LifeOS agent..."
    & $activeCli wallpaper disable 2>$null | Out-Null
    & $activeCli stop 2>$null | Out-Null
    & $activeCli uninstall-registration
} else {
    schtasks /Delete /TN "LifeOS-Agent" /F 2>$null | Out-Null
    reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v "LifeOS" /f 2>$null | Out-Null
    reg delete "HKCU\Software\Google\Chrome\NativeMessagingHosts\com.lifeos.native_host" /f 2>$null | Out-Null
    reg delete "HKCU\Software\Microsoft\Edge\NativeMessagingHosts\com.lifeos.native_host" /f 2>$null | Out-Null
}

# Wait cleanly for ONLY our installed lifeos-agent.exe path (never blind force-kill unrelated processes)
$deadline = (Get-Date).AddSeconds(10)
while ((Get-Date) -lt $deadline) {
    $own = Get-Process -Name "lifeos-agent" -ErrorAction SilentlyContinue | Where-Object {
        try { $_.Path -and ($_.Path.Equals($agentExe, [System.StringComparison]::OrdinalIgnoreCase)) } catch { $false }
    }
    if (-not $own) { break }
    Start-Sleep -Milliseconds 250
}

$stillRunning = Get-Process -Name "lifeos-agent" -ErrorAction SilentlyContinue | Where-Object {
    try { $_.Path -and ($_.Path.Equals($agentExe, [System.StringComparison]::OrdinalIgnoreCase)) } catch { $false }
}
if ($stillRunning) {
    throw "Installed lifeos-agent.exe ($agentExe) is still running after graceful stop. Stop it manually before uninstalling."
}

if (Test-Path $installBin) {
    Remove-Item $installBin -Recurse -Force
    Write-Host "Removed binaries from $installBin"
}

if ($DeleteData) {
    if (Test-Path $installDir) {
        Remove-Item $installDir -Recurse -Force
        Write-Host "Deleted all LifeOS user data in $installDir"
    }
} else {
    Write-Host "User database, PKI, and backups preserved in $installDir (pass -DeleteData to wipe)."
}
