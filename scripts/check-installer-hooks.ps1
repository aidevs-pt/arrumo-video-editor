# Checks the Windows installer hooks against running helpers: the hook stops copies running from
# the install folder and leaves others alone, and a copy still running is moved aside so the new
# one goes in. Usage (Windows): pwsh scripts/check-installer-hooks.ps1
$ErrorActionPreference = 'Stop'

$makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $makensis) { $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe" }
if (-not (Test-Path $makensis)) {
  choco install nsis -y --no-progress | Out-Null
  $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
}

# A space and a quote in the folder, as in C:\Users\O'Neill.
$work = Join-Path $env:RUNNER_TEMP "hooks check"
$dir = Join-Path $work "Arrumo O'Neill"
$elsewhere = Join-Path $work 'elsewhere'
New-Item -ItemType Directory -Force $dir, $elsewhere | Out-Null
$busy = "$env:SystemRoot\System32\PING.EXE"
# Copied first: the 32-bit makensis would read System32 as SysWOW64 and pack a different file.
$new = Join-Path $work 'new-helper.exe'
Copy-Item "$env:SystemRoot\System32\whoami.exe" $new -Force
$helper = Join-Path $dir 'arrumo-workspaces.exe'
$hooks = Join-Path $PSScriptRoot '..\src-tauri\installer\tests\hooks-test.nsi'

function Start-Helper($path) {
  Copy-Item $busy $path -Force
  Start-Process $path -ArgumentList '-n', '600', '127.0.0.1' -PassThru -WindowStyle Hidden
}

function Install([string[]] $defines) {
  $installer = Join-Path $work 'hooks-test.exe'
  & $makensis /V2 "/DOUT_FILE=$installer" "/DINSTALL_DIR=$dir" "/DNEW_EXE=$new" @defines $hooks
  if ($LASTEXITCODE -ne 0) { throw 'makensis failed' }
  Start-Process $installer -ArgumentList '/S' -Wait
}

# What the hook sees, printed when a check fails: the helpers Windows lists, and the hook's own
# query run in 32-bit PowerShell as the installer runs it.
function Show-Helpers {
  Write-Host "install folder: $dir"
  Get-CimInstance Win32_Process -Filter "Name = 'arrumo-workspaces.exe'" |
    Format-Table ProcessId, ExecutablePath -AutoSize | Out-String -Width 400 | Write-Host
  $env:ARRUMO_INSTALL_DIR = $dir
  $query = "Get-CimInstance Win32_Process | Where-Object { `$_.ExecutablePath -and `$_.ExecutablePath.StartsWith(`$env:ARRUMO_INSTALL_DIR + '\', 'OrdinalIgnoreCase') } | ForEach-Object { `$_.ProcessId, `$_.ExecutablePath -join ' ' }"
  & "$env:SystemRoot\SysWOW64\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command $query 2>&1 | Write-Host
}

function Assert($condition, $message) {
  if (-not $condition) { Show-Helpers; throw $message }
  Write-Host "ok: $message"
}

function Same($a, $b) { (Get-FileHash $a).Hash -eq (Get-FileHash $b).Hash }

# The hook stops the copy in the install folder, and only that one.
$inside = Start-Helper $helper
$outside = Start-Helper (Join-Path $elsewhere 'arrumo-workspaces.exe')
Install @()
Assert $inside.HasExited 'the helper in the install folder was stopped'
Assert (-not $outside.HasExited) 'a helper elsewhere keeps running'
Assert (Same $helper $new) 'the new helper was installed'

# Without stopping it, a running copy moves aside and the new one still goes in.
$inside = Start-Helper $helper
Install @('/DMOVE_ONLY')
Assert (-not $inside.HasExited) 'the moved helper keeps running'
Assert (Test-Path "$helper.old") 'the running helper was moved aside'
Assert (Same $helper $new) 'the new helper was installed beside it'

Stop-Process -Id $inside.Id, $outside.Id -Force
Wait-Process -Id $inside.Id, $outside.Id -ErrorAction SilentlyContinue
Install @('/DMOVE_ONLY')
Assert (-not (Test-Path "$helper.old")) 'the next install deletes the moved helper'
