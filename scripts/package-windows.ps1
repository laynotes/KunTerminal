param(
    [ValidateSet('All', 'Zip', 'Nsis')]
    [string]$Format = 'All'
)

$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $version = [regex]::Match((Get-Content 'Cargo.toml' -Raw), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
    if (!$version) { throw 'Could not read the workspace version.' }
    $output = Join-Path (Get-Location) 'dist\windows'
    New-Item -ItemType Directory -Path $output -Force | Out-Null

    if ($Format -ne 'Zip') {
        if (-not (Get-Command cargo-packager -ErrorAction SilentlyContinue)) {
            throw 'cargo-packager is not installed. Run: cargo install cargo-packager --locked'
        }
        if (-not (Get-Command makensis -ErrorAction SilentlyContinue)) {
            throw 'NSIS is not on PATH. Install NSIS and add its install directory to PATH.'
        }
        cargo packager --release --formats nsis --out-dir $output
        if ($LASTEXITCODE -ne 0) { throw 'NSIS packaging failed.' }
    }
    if ($Format -ne 'Nsis') {
        cargo build --release --locked -p kun-gpui
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
        $archName = $env:PROCESSOR_ARCHITEW6432
        if (!$archName) { $archName = $env:PROCESSOR_ARCHITECTURE }
        $architecture = switch ($archName) {
            'AMD64' { 'x64' }
            'ARM64' { 'arm64' }
            'x86' { 'x86' }
            default { if ($archName) { $archName.ToLowerInvariant() } else { 'unknown' } }
        }
        $staging = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('kunterminal-' + [guid]::NewGuid().ToString()))
        try {
            $exe = Join-Path $staging.FullName 'KunTerminal.exe'
            Copy-Item 'target\release\KunTerminal.exe' $exe
            Compress-Archive -LiteralPath $exe -DestinationPath (Join-Path $output "KunTerminal-$version-windows-$architecture.zip") -Force
        } finally {
            Remove-Item -LiteralPath $staging.FullName -Recurse -Force
        }
    }
} finally {
    Pop-Location
}
