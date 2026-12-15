<#
.SYNOPSIS
    Builds Launch from this checkout and installs it over the current Windows copy.

.DESCRIPTION
    Builds target\release\launch.exe, quits the running Launch, copies the new exe to
    %LOCALAPPDATA%\Programs\Launch (where the MSI installs it), adds a Start Menu shortcut
    the first time, and starts the new build. Your data (%APPDATA%\Launch) is never touched.

    From PowerShell in the repo:  .\scripts\update-app.ps1
    If scripts are blocked:       powershell -ExecutionPolicy Bypass -File scripts\update-app.ps1

.PARAMETER Dest
    Install folder. Default: %LOCALAPPDATA%\Programs\Launch.

.PARAMETER NoLaunch
    Install but don't start the new build.

.PARAMETER Background
    Start Launch quietly in the tray (`--background`) without opening the window.

.PARAMETER SkipBuild
    Install the exe already in target\release without building.
#>
[CmdletBinding()]
param(
    [string]$Dest = (Join-Path $env:LOCALAPPDATA "Programs\Launch"),
    [switch]$NoLaunch,
    [switch]$Background,
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$Built = Join-Path $Root "target\release\launch.exe"
$Installed = Join-Path $Dest "launch.exe"

function Stop-Launch([string]$Path) {
    $procs = @(Get-Process -Name launch -ErrorAction SilentlyContinue |
        Where-Object { -not $Path -or $_.Path -eq $Path })
    if ($procs.Count -eq 0) { return }
    Write-Host "==> Quitting Launch ($($procs.Count) running)"
    foreach ($p in $procs) {
        # Ask nicely first (closes its windows), then make sure.
        [void]$p.CloseMainWindow()
    }
    foreach ($p in $procs) {
        if (-not $p.WaitForExit(3000)) { Stop-Process -Id $p.Id -Force }
    }
}

if (-not $SkipBuild) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
        if (Test-Path (Join-Path $cargoBin "cargo.exe")) {
            $env:Path = "$cargoBin;$env:Path"
        } else {
            throw "cargo not found. Install Rust with: winget install Rustlang.Rustup"
        }
    }
    # A copy started straight from target\release locks the exe the build writes.
    Stop-Launch $Built
    Write-Host "==> Building release launch.exe"
    Push-Location $Root
    try {
        & cargo build --release -p launch-app
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

if (-not (Test-Path $Built)) { throw "No build at $Built. Run without -SkipBuild." }

Stop-Launch $null

Write-Host "==> Installing to $Dest"
New-Item -ItemType Directory -Force $Dest | Out-Null
# The exe can stay locked for a moment after the process exits.
for ($i = 0; ; $i++) {
    try { Copy-Item $Built $Installed -Force; break }
    catch { if ($i -ge 10) { throw }; Start-Sleep -Milliseconds 300 }
}

$StartMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$Shortcut = Join-Path $StartMenu "Launch.lnk"
if (-not (Test-Path $Shortcut)) {
    Write-Host "==> Adding Start Menu shortcut"
    $shell = New-Object -ComObject WScript.Shell
    $lnk = $shell.CreateShortcut($Shortcut)
    $lnk.TargetPath = $Installed
    $lnk.WorkingDirectory = $Dest
    $lnk.Description = "Launch"
    $lnk.Save()
}

$version = (Get-Item $Installed).VersionInfo.ProductVersion
Write-Host "==> Installed Launch $version"

if (-not $NoLaunch) {
    Write-Host "==> Starting Launch"
    # Start detached and without the dev data dir a shell might have set.
    $saved = $env:LAUNCH_DATA_DIR
    Remove-Item Env:LAUNCH_DATA_DIR -ErrorAction SilentlyContinue
    try {
        if ($Background) {
            Start-Process -FilePath $Installed -ArgumentList "--background" -WorkingDirectory $Dest
        } else {
            Start-Process -FilePath $Installed -WorkingDirectory $Dest
        }
    }
    finally { if ($saved) { $env:LAUNCH_DATA_DIR = $saved } }
}
