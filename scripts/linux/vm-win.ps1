<#
.SYNOPSIS
    Drives the VirtualBox "Launch-Arch-Hyprland" VM for testing Launch on Linux.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\linux\vm-win.ps1 start
    powershell -ExecutionPolicy Bypass -File scripts\linux\vm-win.ps1 sync
    powershell -ExecutionPolicy Bypass -File scripts\linux\vm-win.ps1 ssh "cd ~/launch && cargo check -p launch-app"
    powershell -ExecutionPolicy Bypass -File scripts\linux\vm-win.ps1 shot
    powershell -ExecutionPolicy Bypass -File scripts\linux\vm-win.ps1 stop
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet("start", "stop", "ssh", "sync", "shot", "status")]
    [string]$Command = "ssh",
    [Parameter(Position = 1, ValueFromRemainingArguments = $true)]
    [string[]]$Rest,
    [switch]$Headless
)

$ErrorActionPreference = "Stop"
$Repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$VmName = if ($env:LAUNCH_VM) { $env:LAUNCH_VM } else { "Launch-Arch-Hyprland" }
$VBoxManage = "C:\Program Files\Oracle\VirtualBox\VBoxManage.exe"
$Key = Join-Path $Repo "target\linux-vm\id_ed25519"
$SshPort = 2222
$SshOpts = @(
    "-i", $Key,
    "-p", "$SshPort",
    "-o", "StrictHostKeyChecking=no",
    "-o", "UserKnownHostsFile=/dev/null",
    "-o", "LogLevel=ERROR",
    "-o", "ConnectTimeout=10"
)

$SessionEnv = @'
export XDG_RUNTIME_DIR=/run/user/1000 LAUNCH_DATA_DIR=/tmp/launch-data LIBGL_ALWAYS_SOFTWARE=1 WLR_RENDERER_ALLOW_SOFTWARE=1 AQ_NO_MODIFIERS=1
hypr_pid=$(pgrep -o -f "Hyprland --watchdog-fd" || pgrep -o -x Hyprland || true)
for d in "$XDG_RUNTIME_DIR"/hypr/*/; do
  if [ -n "$hypr_pid" ] && [ "$(head -1 "${d}hyprland.lock" 2>/dev/null)" = "$hypr_pid" ]; then
    export HYPRLAND_INSTANCE_SIGNATURE=$(basename "$d") WAYLAND_DISPLAY=$(sed -n 2p "${d}hyprland.lock")
  fi
done
export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
[ -f ~/.cargo/env ] && . ~/.cargo/env
[ -d ~/.cargo/bin ] && export PATH="$HOME/.cargo/bin:$PATH"
'@ -replace "`r`n", "`n"

# ssh.exe writes to stderr while the VM boots ("Connection timed out during banner exchange").
# Windows PowerShell 5.1 turns native stderr into a terminating error under
# $ErrorActionPreference = "Stop", even with 2>$null, so probe through cmd.exe instead.
function Test-VmSsh {
    param([string]$RemoteCmd = "true")
    $optStr = ($SshOpts | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join " "
    cmd /c "ssh.exe $optStr dev@127.0.0.1 `"$RemoteCmd`" >nul 2>nul"
    return ($LASTEXITCODE -eq 0)
}

function Get-VmState {
    if (-not (Test-Path $VBoxManage)) { throw "VBoxManage.exe not found at $VBoxManage" }
    $info = & $VBoxManage showvminfo $VmName --machinereadable 2>$null
    if ($LASTEXITCODE -ne 0) { return "missing" }
    $line = $info | Where-Object { $_ -like "VMState=*" } | Select-Object -First 1
    if ($line -match 'VMState="([^"]+)"') { return $Matches[1] }
    return "unknown"
}

switch ($Command) {
    "status" {
        Get-VmState
    }
    "start" {
        $state = Get-VmState
        if ($state -ne "running") {
            $mode = if ($Headless) { "headless" } else { "gui" }
            & $VBoxManage startvm $VmName --type $mode
            if ($LASTEXITCODE -ne 0) { throw "VBoxManage startvm failed" }
        }
        for ($i = 0; $i -lt 60; $i++) {
            if (Test-VmSsh) {
                Write-Output "SSH ready on 127.0.0.1:$SshPort"
                exit 0
            }
            Start-Sleep -Seconds 2
        }
        throw "VM did not answer SSH within 120s"
    }
    "stop" {
        if ((Get-VmState) -eq "running") {
            Test-VmSsh "sudo poweroff" | Out-Null
            for ($i = 0; $i -lt 25; $i++) {
                if ((Get-VmState) -eq "poweroff") { exit 0 }
                Start-Sleep -Seconds 1
            }
            & $VBoxManage controlvm $VmName acpipowerbutton 2>$null | Out-Null
            Start-Sleep -Seconds 5
            if ((Get-VmState) -ne "poweroff") {
                & $VBoxManage controlvm $VmName poweroff | Out-Null
            }
        }
    }
    "ssh" {
        if (-not $Rest -or $Rest.Count -eq 0) {
            & ssh.exe @SshOpts "dev@127.0.0.1"
            exit $LASTEXITCODE
        }
        $remoteCmd = $Rest -join " "
        $payload = ($SessionEnv + "`n" + $remoteCmd) -replace "`r`n", "`n"
        $tmpScript = [System.IO.Path]::GetTempFileName()
        try {
            [System.IO.File]::WriteAllText($tmpScript, $payload, [System.Text.UTF8Encoding]::new($false))
            $optStr = ($SshOpts | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join " "
            cmd /c "ssh.exe $optStr dev@127.0.0.1 `"bash -l -s`" < `"$tmpScript`""
            exit $LASTEXITCODE
        } finally {
            Remove-Item -Force -ErrorAction SilentlyContinue $tmpScript
        }
    }
    "sync" {
        $tmpTgz = Join-Path $env:TEMP ("launch-sync-" + [guid]::NewGuid().ToString("N") + ".tar.gz")
        try {
            & tar.exe -C $Repo --exclude=target --exclude=.git -czf $tmpTgz .
            if ($LASTEXITCODE -ne 0) { throw "tar.exe failed" }
            $remote = "mkdir -p ~/launch && find ~/launch -mindepth 1 -maxdepth 1 ! -name target -exec rm -rf {} + && tar -xzf - -C ~/launch"
            $optStr = ($SshOpts | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join " "
            cmd /c "ssh.exe $optStr dev@127.0.0.1 `"$remote`" < `"$tmpTgz`""
            if ($LASTEXITCODE -ne 0) { throw "sync extract failed ($LASTEXITCODE)" }
            Write-Output "Synced $Repo -> ~/launch (excluding target/ and .git/)"
        } finally {
            Remove-Item -Force -ErrorAction SilentlyContinue $tmpTgz
        }
    }
    "shot" {
        $out = if ($Rest -and $Rest.Count -gt 0) { $Rest[0] } else { Join-Path $Repo "target\linux-vm\shot.png" }
        $outDir = Split-Path -Parent $out
        if ($outDir) { New-Item -ItemType Directory -Force $outDir | Out-Null }
        $script = ($SessionEnv + "`ngrim -t png -") -replace "`r`n", "`n"
        $b64 = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($script))
        $optStr = ($SshOpts | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join " "
        cmd /c "ssh.exe $optStr dev@127.0.0.1 `"echo $b64 | base64 -d | bash`" > `"$out`""
        if ($LASTEXITCODE -ne 0) { throw "grim screenshot failed" }
        Write-Output $out
    }
}
