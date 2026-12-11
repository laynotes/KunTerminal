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
        cargo packager --release --formats nsis --out-dir $output
        if ($LASTEXITCODE -ne 0) { throw 'NSIS packaging failed.' }
    }
    if ($Format -ne 'Nsis') {
        cargo build --release --locked -p kun-gpui
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
        $architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
        $staging = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('kunterminal-' + [guid]::NewGuid().ToString()))
        try {
            $exe = Join-Path $staging.FullName 'KunTerminal.exe'
            Copy-Item 'target\release\kun-gpui.exe' $exe
            Compress-Archive -LiteralPath $exe -DestinationPath (Join-Path $output "KunTerminal-$version-windows-$architecture.zip") -Force
        } finally {
            Remove-Item -LiteralPath $staging.FullName -Recurse -Force
        }
    }
} finally {
    Pop-Location
}
