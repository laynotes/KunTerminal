$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$installer = $env:KUN_UPDATE_INSTALLER
$isEn = $env:KUN_UPDATE_LANG -eq 'en'
$locked = $null

function Show-UpdatePrompt([string]$message) {
    Add-Type -AssemblyName System.Windows.Forms
    $result = [System.Windows.Forms.MessageBox]::Show(
        $message,
        $(if ($isEn) { 'KunTerminal Update' } else { 'KunTerminal 更新' }),
        [System.Windows.Forms.MessageBoxButtons]::OKCancel,
        [System.Windows.Forms.MessageBoxIcon]::Warning
    )
    return $result -eq [System.Windows.Forms.DialogResult]::OK
}

function Get-TargetProcesses([string]$targetExe, [string]$exeName) {
    $escaped = $exeName.Replace("'", "''")
    $query = "SELECT ProcessId, ExecutablePath, CommandLine FROM Win32_Process WHERE Name='$escaped'"
    $searcher = New-Object System.Management.ManagementObjectSearcher($query)
    $matches = @()
    try {
        foreach ($proc in $searcher.Get()) {
            $execPath = $proc['ExecutablePath']
            if ([string]::IsNullOrWhiteSpace($execPath)) {
                continue
            }
            $normalized = [System.IO.Path]::GetFullPath(($execPath -replace '^\\\\\?\\', ''))
            if ($normalized -ieq $targetExe) {
                $cmd = [string]$proc['CommandLine']
                $isMcp = $cmd -match '(^|\s)"?--mcp-stdio"?(\s|$)'
                $isDaemon = $cmd -match '(^|\s)"?--core-daemon"?(\s|$)'
                $matches += [PSCustomObject]@{
                    Id     = [int]$proc['ProcessId']
                    Mcp    = [bool]$isMcp
                    Daemon = [bool]$isDaemon
                }
            }
        }
    } finally {
        $searcher.Dispose()
    }
    return $matches
}

function Stop-And-Wait([object[]]$procs, [string]$targetExe, [string]$exeName, [bool]$mcpOnly) {
    foreach ($p in $procs) {
        Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    }
    $targetIds = @($procs | ForEach-Object { $_.Id })
    for ($i = 0; $i -lt 25; $i++) {
        Start-Sleep -Milliseconds 200
        if ($mcpOnly) {
            $remaining = @(Get-TargetProcesses -targetExe $targetExe -exeName $exeName | Where-Object { $_.Mcp -and ($targetIds -contains $_.Id) })
        } else {
            $remaining = @(Get-TargetProcesses -targetExe $targetExe -exeName $exeName | Where-Object { -not $_.Mcp })
        }
        if ($remaining.Count -eq 0) {
            return $true
        }
    }
    return $false
}

try {
    $parent = Get-Process -Id ([int]$env:KUN_UPDATE_PID) -ErrorAction SilentlyContinue
    if ($parent -and -not $parent.WaitForExit(60000)) {
        throw $(if ($isEn) { 'The previous KunTerminal process has not exited.' } else { '上一个 KunTerminal 进程尚未退出。' })
    }

    $targetExe = [System.IO.Path]::GetFullPath(($env:KUN_UPDATE_EXE -replace '^\\\\\?\\', ''))
    $installDir = [System.IO.Path]::GetDirectoryName($targetExe)
    $exeName = [System.IO.Path]::GetFileName($targetExe)

    $appProcs = @()
    for ($i = 0; $i -lt 50; $i++) {
        $all = @(Get-TargetProcesses -targetExe $targetExe -exeName $exeName)
        $appProcs = @($all | Where-Object { -not $_.Mcp })
        if ($appProcs.Count -eq 0) {
            break
        }
        Start-Sleep -Milliseconds 200
    }

    if ($appProcs.Count -gt 0) {
        $labels = @($appProcs | ForEach-Object {
            if ($_.Daemon) {
                if ($isEn) { "background session service (--core-daemon, PID $($_.Id))" } else { "后台会话服务（--core-daemon，PID $($_.Id)）" }
            } else {
                if ($isEn) { "KunTerminal (PID $($_.Id))" } else { "KunTerminal 主进程（PID $($_.Id)）" }
            }
        })
        $list = $labels -join $(if ($isEn) { ', ' } else { '、' })
        $msg = if ($isEn) {
            "The following KunTerminal process(es) in this install folder are still running:`n$list`n`nClick OK to terminate them and continue updating."
        } else {
            "检测到当前安装目录仍有以下 KunTerminal 进程在运行：`n$list`n`n点击确定以结束这些进程并继续更新。"
        }
        if (-not (Show-UpdatePrompt $msg)) {
            return
        }
        if (-not (Stop-And-Wait -procs $appProcs -targetExe $targetExe -exeName $exeName -mcpOnly $false)) {
            throw $(if ($isEn) { 'Failed to stop the remaining KunTerminal process(es) in this install folder.' } else { '无法结束当前安装目录中残留的 KunTerminal 进程，请手动关闭后重试。' })
        }
    }

    $all = @(Get-TargetProcesses -targetExe $targetExe -exeName $exeName)
    $mcpProcs = @($all | Where-Object { $_.Mcp })
    if ($mcpProcs.Count -gt 0) {
        $pids = (@($mcpProcs | ForEach-Object { "PID $($_.Id)" })) -join ', '
        $msg = if ($isEn) {
            "Detected $($mcpProcs.Count) MCP stdio process(es) (KunTerminal.exe --mcp-stdio, typically started by an external AI client such as Codex, Claude, or Cursor) using this install folder:`n$pids`n`nClick OK to terminate them and continue updating."
        } else {
            "检测到当前安装目录有 $($mcpProcs.Count) 个 MCP 服务进程（KunTerminal.exe --mcp-stdio，通常由外部 AI 客户端如 Codex、Claude 或 Cursor 启动）正在占用程序文件：`n$pids`n`n点击确定以结束这些同目录进程并继续更新。"
        }
        if (-not (Show-UpdatePrompt $msg)) {
            return
        }
        if (-not (Stop-And-Wait -procs $mcpProcs -targetExe $targetExe -exeName $exeName -mcpOnly $true)) {
            throw $(if ($isEn) { 'Failed to stop the MCP stdio process(es) in this install folder. Close the external AI client and try again.' } else { '无法结束当前安装目录中的 MCP 服务进程，请先关闭相关外部 AI 客户端后重试。' })
        }
    }

    $locked = [System.IO.File]::Open($installer, 'Open', 'Read', 'Read')
    if ((Get-FileHash -Algorithm SHA256 -InputStream $locked).Hash -ne $env:KUN_UPDATE_SHA256) {
        throw $(if ($isEn) { 'The installer checksum changed.' } else { '更新安装程序校验值发生变化。' })
    }

    # /D must be the final, unquoted argument per NSIS command-line rules.
    $proc = Start-Process -FilePath $installer -ArgumentList "/P /R /NS /D=$installDir" -PassThru -Wait
    if ($proc.ExitCode -ne 0 -and $proc.ExitCode -ne 1) {
        throw $(if ($isEn) { "The installer exited with code $($proc.ExitCode)." } else { "更新安装程序异常退出（退出码：$($proc.ExitCode)）。" })
    }
} catch {
    Add-Type -AssemblyName System.Windows.Forms
    [void][System.Windows.Forms.MessageBox]::Show(
        $_.Exception.Message,
        $(if ($isEn) { 'KunTerminal Update' } else { 'KunTerminal 更新' }),
        [System.Windows.Forms.MessageBoxButtons]::OK,
        [System.Windows.Forms.MessageBoxIcon]::Error
    )
} finally {
    if ($locked) {
        $locked.Dispose()
    }
    try {
        if ($installer -and [System.IO.File]::Exists($installer)) {
            [System.IO.File]::Delete($installer)
        }
        $dir = if ($installer) { [System.IO.Path]::GetDirectoryName($installer) } else { $null }
        if ($dir -and [System.IO.Directory]::Exists($dir)) {
            [System.IO.Directory]::Delete($dir)
        }
    } catch {
    }
}
