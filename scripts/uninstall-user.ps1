param(
    [switch]$DeleteData
)

$ErrorActionPreference = "Stop"

$installDir = Join-Path $env:LOCALAPPDATA "LifeOS"
$installBin = Join-Path $installDir "bin"
$cliExe = Join-Path $installBin "lifeos.exe"
$repoCli = Join-Path (Split-Path -Parent $PSScriptRoot) "target\release\lifeos.exe"

if (Test-Path $cliExe) {
    & $cliExe stop 2>$null | Out-Null
    & $cliExe uninstall-registration
} elseif (Test-Path $repoCli) {
    & $repoCli stop 2>$null | Out-Null
    & $repoCli uninstall-registration
} else {
    schtasks /Delete /TN "LifeOS-Agent" /F 2>$null | Out-Null
    reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v "LifeOS-Agent" /f 2>$null | Out-Null
    reg delete "HKCU\Software\Google\Chrome\NativeMessagingHosts\com.lifeos.native_host" /f 2>$null | Out-Null
    reg delete "HKCU\Software\Microsoft\Edge\NativeMessagingHosts\com.lifeos.native_host" /f 2>$null | Out-Null
}

Start-Sleep -Milliseconds 300
Get-Process -Name "lifeos-agent" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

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
