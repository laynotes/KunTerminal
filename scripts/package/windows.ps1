param(
    [ValidateSet('All', 'Zip', 'Nsis')]
    [string]$Format = 'All'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Push-Location $root
try {
    $version = & node scripts/release.mjs version
    if ($LASTEXITCODE -ne 0 -or -not $version) { throw 'Could not read the workspace version.' }
    $version = "$version".Trim()
    $output = Join-Path $root 'dist\windows'
    New-Item -ItemType Directory -Path $output -Force | Out-Null

    if ($Format -ne 'Zip') {
        if (-not (Get-Command cargo-packager -ErrorAction SilentlyContinue)) {
            throw 'cargo-packager is not installed. Run: cargo install cargo-packager --locked --version 0.11.8'
        }
        & node scripts/release.mjs package nsis $output
        if ($LASTEXITCODE -ne 0) { throw 'NSIS packaging failed.' }
    }
    if ($Format -ne 'Nsis') {
        & cargo build --release --locked -p kun-gpui
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
        $archName = $env:PROCESSOR_ARCHITEW6432
        if (-not $archName) { $archName = $env:PROCESSOR_ARCHITECTURE }
        $architecture = switch ($archName) {
            'AMD64' { 'x64' }
            'ARM64' { 'arm64' }
            'x86' { 'x86' }
            default { if ($archName) { $archName.ToLowerInvariant() } else { 'unknown' } }
        }
        $zip = Join-Path $output "KunTerminal-$version-windows-$architecture.zip"
        $staging = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('kunterminal-' + [guid]::NewGuid().ToString()))
        try {
            $exe = Join-Path $staging.FullName 'KunTerminal.exe'
            Copy-Item 'target\release\KunTerminal.exe' $exe
            Compress-Archive -LiteralPath $exe -DestinationPath $zip -Force
        } finally {
            Remove-Item -LiteralPath $staging.FullName -Recurse -Force
        }
        Write-Host "==> Created $zip"
    }
    Write-Host "==> Packaging complete: $output ($Format)"
} finally {
    Pop-Location
}
