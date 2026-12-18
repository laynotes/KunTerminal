# Never use NSIS silent mode: leave installation and relaunch under user control.
$ErrorActionPreference = 'Stop'
$installer = $env:KUN_UPDATE_INSTALLER
$locked = $null
try {
    $parent = Get-Process -Id ([int]$env:KUN_UPDATE_PID) -ErrorAction SilentlyContinue
    if ($parent -and -not $parent.WaitForExit(60000)) {
        throw 'The previous application has not exited.'
    }
    if (Get-Process -Name KunTerminal -ErrorAction SilentlyContinue) {
        throw 'KunTerminal or its background service is still running.'
    }
    $locked = [System.IO.File]::Open($installer, 'Open', 'Read', 'Read')
    if ((Get-FileHash -Algorithm SHA256 -InputStream $locked).Hash -ne $env:KUN_UPDATE_SHA256) {
        throw 'The installer checksum changed.'
    }
    Start-Process -FilePath $installer -Wait
} catch {
    Add-Type -AssemblyName System.Windows.Forms
    [void][System.Windows.Forms.MessageBox]::Show($_.Exception.Message, 'KunTerminal Update')
} finally {
    if ($locked) { $locked.Dispose() }
    [System.IO.File]::Delete($installer)
    [System.IO.Directory]::Delete([System.IO.Path]::GetDirectoryName($installer))
}
