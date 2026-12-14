# Build with an existing, trusted certificate in the current user's Windows store.
param([string]$Thumbprint = $env:SAYLO_SIGNING_THUMBPRINT)
$ErrorActionPreference = 'Stop'
$identity = @(Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Where-Object {
    $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) -and $_.NotBefore -le (Get-Date) -and
    (!$Thumbprint -or $_.Thumbprint -eq $Thumbprint)
})
if ($identity.Count -ne 1) { throw "Select a valid code-signing certificate with SAYLO_SIGNING_THUMBPRINT." }
$override = Join-Path ([IO.Path]::GetTempPath()) ("saylo-sign-" + [guid]::NewGuid() + ".json")
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $config = @{bundle=@{windows=@{
        certificateThumbprint=$identity[0].Thumbprint
        digestAlgorithm='sha256'
        timestampUrl='http://timestamp.digicert.com'
        tsp=$true
    }}}
    [IO.File]::WriteAllText($override,($config | ConvertTo-Json -Depth 5))
    bun run tauri build --bundles nsis --config $override
    if ($LASTEXITCODE -ne 0) {throw "Build failed."}
    $installer = Get-ChildItem src-tauri/target/release/bundle/nsis/*-setup.exe | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    foreach ($file in @($installer.FullName, 'src-tauri/target/release/handy.exe')) {
        $signature = Get-AuthenticodeSignature -LiteralPath $file
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $identity[0].Thumbprint) {
            throw "Invalid signature on $file"
        }
    }
} finally {
    Pop-Location
    if (Test-Path -LiteralPath $override) {Remove-Item -LiteralPath $override}
}
