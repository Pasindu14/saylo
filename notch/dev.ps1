# Dev loop: stop the running notch, build the debug exe, start it without a console window.
# Usage: .\dev.ps1            build + run
#        .\dev.ps1 -Debug     also write a verbose trace to %LOCALAPPDATA%\NotchIsland\notch.log
param([switch]$Debug)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

Get-Process notch-island -ErrorAction SilentlyContinue | Stop-Process -Force
# cargo reports progress on stderr; run it through cmd so PowerShell doesn't treat that as an error.
cmd /c 'cargo build 2>&1' | Out-Host
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

if ($Debug) { $env:NOTCH_DEBUG = '1' } else { Remove-Item Env:NOTCH_DEBUG -ErrorAction SilentlyContinue }
Start-Process -FilePath "$PSScriptRoot\target\debug\notch-island.exe" -WindowStyle Hidden
Write-Host "notch-island (dev) running"
