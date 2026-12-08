<#
.SYNOPSIS
  Install Grandmaster Forge for the current user, with Start menu and desktop shortcuts.

.DESCRIPTION
  Builds the release app (unless -NoBuild), copies it to
  %LOCALAPPDATA%\Programs\Grandmaster Forge as "Grandmaster Forge.exe", brings along
  the Lc0/Maia engines folder and the .env file (database path, API keys), and creates
  "Grandmaster Forge" shortcuts in the Start menu and on the desktop.
  Run it again after pulling updates to reinstall; -Uninstall removes it all again
  (your database is never touched: it lives wherever FORGE_DB in .env points).

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\install.ps1
  powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -EnginesFrom C:\path\to\engines
  powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -Uninstall
#>
param(
    [switch]$NoBuild,
    [switch]$Uninstall,
    [string]$EnginesFrom = "",
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\Grandmaster Forge")
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$appName = "Grandmaster Forge"
$exeName = "$appName.exe"
$startMenuLink = Join-Path ([Environment]::GetFolderPath("Programs")) "$appName.lnk"
$desktopLink = Join-Path ([Environment]::GetFolderPath("Desktop")) "$appName.lnk"
$updateLink = Join-Path ([Environment]::GetFolderPath("Programs")) "Update $appName.lnk"

function Stop-Forge {
    Get-Process -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) } |
        Stop-Process -Force
}

if ($Uninstall) {
    Stop-Forge
    foreach ($p in @($startMenuLink, $desktopLink, $updateLink)) { if (Test-Path $p) { Remove-Item $p -Force } }
    if (Test-Path $InstallDir) { Remove-Item $InstallDir -Recurse -Force }
    Write-Host "Uninstalled $appName (database left in place)."
    return
}

# 1. Build
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo "target" }
if (-not $NoBuild) {
    Push-Location $repo
    try {
        cargo build --release -p app
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    } finally { Pop-Location }
}
$builtExe = Join-Path $target "release\app.exe"
if (-not (Test-Path $builtExe)) { throw "No release build at $builtExe (run without -NoBuild)." }

# 2. Copy the app
Stop-Forge
New-Item -ItemType Directory -Force $InstallDir | Out-Null
Copy-Item $builtExe (Join-Path $InstallDir $exeName) -Force
$mock = Join-Path $target "release\mock-stockfish.exe"
if (Test-Path $mock) { Copy-Item $mock $InstallDir -Force }  # used only when no real Stockfish is found

# 3. Engines (Lc0 + Maia weights): explicit source, else the repo's engines folder
if (-not $EnginesFrom) { $EnginesFrom = Join-Path $repo "engines" }
if (Test-Path $EnginesFrom) {
    $dest = Join-Path $InstallDir "engines"
    New-Item -ItemType Directory -Force $dest | Out-Null
    Copy-Item (Join-Path $EnginesFrom "*") $dest -Recurse -Force
    Write-Host "Engines copied from $EnginesFrom"
} elseif (Test-Path (Join-Path $InstallDir "engines")) {
    Write-Host "Keeping the engines already installed."
} else {
    Write-Host "No engines folder found; Maia bots stay off until LC0_PATH is set in .env."
}

# 4. Settings: the app reads .env from its working directory (the shortcut's Start in)
$envFile = Join-Path $repo ".env"
if (Test-Path $envFile) {
    Copy-Item $envFile (Join-Path $InstallDir ".env") -Force
} elseif (-not (Test-Path (Join-Path $InstallDir ".env"))) {
    # Without FORGE_DB the database would be created next to the app.
    Set-Content -Path (Join-Path $InstallDir ".env") -Value "FORGE_DB=$(Join-Path $InstallDir 'forge.db')" -Encoding ascii
}

# 5. Shortcuts
$shell = New-Object -ComObject WScript.Shell
foreach ($link in @($startMenuLink, $desktopLink)) {
    $s = $shell.CreateShortcut($link)
    $s.TargetPath = Join-Path $InstallDir $exeName
    $s.WorkingDirectory = $InstallDir
    $s.IconLocation = "$(Join-Path $InstallDir $exeName),0"
    $s.Description = "Chess training: repertoire, drills, puzzles and game review"
    $s.Save()
}
# "Update Grandmaster Forge": pull main, rebuild, reinstall from this source folder.
$u = $shell.CreateShortcut($updateLink)
$u.TargetPath = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
$u.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $PSScriptRoot 'update.ps1')`" -Relaunch"
$u.WorkingDirectory = $repo
$u.IconLocation = "$(Join-Path $InstallDir $exeName),0"
$u.Description = "Pull the latest Grandmaster Forge from GitHub, rebuild and reinstall"
$u.Save()

Write-Host "Installed $appName to $InstallDir"
Write-Host "Shortcuts: $startMenuLink"
Write-Host "           $desktopLink"
Write-Host "           $updateLink"
