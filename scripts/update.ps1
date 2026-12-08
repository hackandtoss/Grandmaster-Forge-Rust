<#
.SYNOPSIS
  Update the installed Grandmaster Forge from GitHub: pull main, rebuild, reinstall, relaunch.

.DESCRIPTION
  Started by Settings -> Updates -> "Update now" (or the "Update Grandmaster Forge" Start
  menu entry). Waits for the running app to close, then in this source folder:
  fast-forwards main from origin (refusing if you have uncommitted changes or are on
  another branch), builds the release app and reinstalls it with install.ps1 -NoBuild.
  If anything fails, the installed app is left as it was and relaunched.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\update.ps1 -Relaunch
  powershell -ExecutionPolicy Bypass -File scripts\update.ps1 -NoPull   # reinstall what is checked out
#>
param(
    [int]$WaitPid = 0,
    [switch]$Relaunch,
    [switch]$NoPull
)

$repo = Split-Path -Parent $PSScriptRoot
$installDir = Join-Path $env:LOCALAPPDATA "Programs\Grandmaster Forge"
$exe = Join-Path $installDir "Grandmaster Forge.exe"
try { $Host.UI.RawUI.WindowTitle = "Updating Grandmaster Forge" } catch {}

function Start-Forge {
    if ($Relaunch -and (Test-Path $exe)) {
        Start-Process -FilePath $exe -WorkingDirectory $installDir
    }
}

function Stop-Update([string]$message) {
    Write-Host ""
    Write-Host "Update failed: $message" -ForegroundColor Red
    Write-Host "The installed app was not changed."
    Pop-Location -ErrorAction SilentlyContinue
    Start-Forge
    Read-Host "Press Enter to close"
    exit 1
}

if ($WaitPid -gt 0) {
    Write-Host "Waiting for Grandmaster Forge to close..."
    Wait-Process -Id $WaitPid -Timeout 60 -ErrorAction SilentlyContinue
}

Push-Location $repo
$before = git rev-parse --short HEAD

if (-not $NoPull) {
    $branch = git rev-parse --abbrev-ref HEAD
    if ($branch -ne "main") {
        Stop-Update "the source folder $repo is on branch '$branch', not main. Switch to main, or run update.ps1 -NoPull to install what is checked out."
    }
    $dirty = git status --porcelain --untracked-files=no
    if ($dirty) {
        Stop-Update "the source folder $repo has uncommitted changes. Commit or stash them first."
    }
    Write-Host "Pulling the latest main from GitHub..."
    git pull --ff-only origin main
    if ($LASTEXITCODE -ne 0) { Stop-Update "git pull failed (see above)." }
}

Write-Host ""
Write-Host "Building the release app (this takes a few minutes)..."
cargo build --release -p app
if ($LASTEXITCODE -ne 0) { Stop-Update "the build failed (see above)." }

try {
    & (Join-Path $PSScriptRoot "install.ps1") -NoBuild
} catch {
    Stop-Update "installing the new build failed: $_"
}

$after = git log -1 --format="%h %s"
Pop-Location
Write-Host ""
if ($before -eq ($after -split ' ')[0]) {
    Write-Host "Reinstalled $after" -ForegroundColor Green
} else {
    Write-Host "Updated $before -> $after" -ForegroundColor Green
}
Start-Forge
Start-Sleep -Seconds 3
