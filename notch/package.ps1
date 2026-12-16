<#
.SYNOPSIS
  Builds the MSIX package for Notch Island.

.DESCRIPTION
  1. cargo build --release
  2. Stages dist\layout (exe, manifest with version, icons drawn in code)
  3. Packs dist\NotchIsland_<version>_x64.msix and signs it

  -Register   installs the staged layout for this user (needs Developer Mode, no certificate trust).
              Re-run after each build; the running copy is stopped first.
  -Publisher  certificate subject to sign with. Defaults to a self-signed "CN=Bitlabs Dev" in the
              CurrentUser store, created on first run. A self-signed package only installs on machines
              that trust that certificate; use a real code-signing certificate for release.

.EXAMPLE
  .\package.ps1 -Register
#>
param(
    [switch]$Register,
    [string]$Publisher = 'CN=Bitlabs Dev'
)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$dist = Join-Path $root 'dist'
$layout = Join-Path $dist 'layout'

$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Directory |
    Where-Object { Test-Path (Join-Path $_.FullName 'x64\makeappx.exe') } |
    Sort-Object Name -Descending | Select-Object -First 1
if (-not $sdk) { throw 'Windows SDK not found (need makeappx.exe and signtool.exe).' }
$makeappx = Join-Path $sdk.FullName 'x64\makeappx.exe'
$signtool = Join-Path $sdk.FullName 'x64\signtool.exe'

# A running copy locks the exe in the layout.
Get-Process notch-island -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300

Push-Location $root
try {
    # Through cmd so cargo's progress on stderr isn't treated as a PowerShell error.
    cmd /c 'cargo build --release 2>&1' | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
} finally { Pop-Location }

$semver = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$version = "$($semver -replace '-.*$', '').0"

if (Test-Path $layout) { Remove-Item $layout -Recurse -Force }
New-Item -ItemType Directory -Force (Join-Path $layout 'Assets') | Out-Null
Copy-Item (Join-Path $root 'target\release\notch-island.exe') $layout
(Get-Content (Join-Path $root 'package\AppxManifest.xml') -Raw).Replace('$VERSION$', $version).Replace('$PUBLISHER$', $Publisher) |
    Set-Content (Join-Path $layout 'AppxManifest.xml') -Encoding UTF8

# Icons: the notch silhouette (dark pill, light rim), anti-aliased, on a transparent background.
Add-Type -AssemblyName System.Drawing
function New-Icon([int]$size, [string]$path, [double]$fill = 0.78) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'
    $w = $size * $fill; $h = $w * 0.46; $x = ($size - $w) / 2; $y = ($size - $h) / 2; $r = $h
    $gp = New-Object System.Drawing.Drawing2D.GraphicsPath
    $gp.AddArc($x, $y, $r, $r, 90, 180); $gp.AddArc($x + $w - $r, $y, $r, $r, 270, 180); $gp.CloseFigure()
    $g.FillPath((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 14, 14, 16))), $gp)
    $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(235, 235, 235, 240)), ([math]::Max(1.0, $size / 22.0))
    $g.DrawPath($pen, $gp)
    $dot = $h * 0.22
    $g.FillEllipse((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 255, 90, 10))), $x + $w - $r * 0.5 - $dot, $y + ($h - $dot) / 2, $dot, $dot)
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
}
$assets = Join-Path $layout 'Assets'
New-Icon 44 (Join-Path $assets 'Square44x44Logo.png') 0.9
New-Icon 150 (Join-Path $assets 'Square150x150Logo.png') 0.66
New-Icon 50 (Join-Path $assets 'StoreLogo.png') 0.9
# Unplated taskbar/Start sizes so Windows doesn't draw the icon on a coloured tile.
foreach ($s in 16, 24, 32, 48, 256) {
    New-Icon $s (Join-Path $assets "Square44x44Logo.targetsize-$($s)_altform-unplated.png") 0.92
}

if ($Register) {
    Get-AppxPackage -Name 'Bitlabs.NotchIsland' | Remove-AppxPackage
    Add-AppxPackage -Register (Join-Path $layout 'AppxManifest.xml')
    $pkg = Get-AppxPackage -Name 'Bitlabs.NotchIsland'
    Start-Process "shell:AppsFolder\$($pkg.PackageFamilyName)!App"
    "Registered $($pkg.PackageFullName) and started it."
    return
}

$msix = Join-Path $dist "NotchIsland_$($version)_x64.msix"
& $makeappx pack /d $layout /p $msix /o /nv | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'makeappx failed' }

$cert = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Where-Object Subject -eq $Publisher | Select-Object -First 1
if (-not $cert) {
    if ($Publisher -ne 'CN=Bitlabs Dev') { throw "No code-signing certificate '$Publisher' in CurrentUser\My." }
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $Publisher -CertStoreLocation Cert:\CurrentUser\My `
        -KeyUsage DigitalSignature -FriendlyName 'Notch Island dev signing' -NotAfter (Get-Date).AddYears(3) `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
}
& $signtool sign /fd SHA256 /sha1 $cert.Thumbprint $msix | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'signtool failed' }
"Built and signed $msix with '$Publisher' ($($cert.Thumbprint))."
