# Builds the Windows installer and signs it for the updater.
#
#   .\scripts\release\build-installer.ps1 -KeyFile <farder-update.key> -PasswordFile <password.txt> [-Config <extra.json>] [-Out <folder>]
#
# -Config is merged over tauri.conf.json (the update test uses it for its own name, key and address). The version is
# the one in tauri.conf.json, or in -Config. The key never goes into the repository; see docs/modules/updates.md.
# Leaves <installer>.exe and <installer>.exe.sig in -Out. It publishes nothing.
param(
    [Parameter(Mandatory)][string]$KeyFile,
    [string]$PasswordFile,
    [string]$Config,
    [string]$Out = (Join-Path $env:USERPROFILE "farder-release"),
    [int]$Jobs = 4
)
$ErrorActionPreference = "Stop"
(Get-Process -Id $PID).PriorityClass = "Idle"   # somebody is using this PC
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $repo
$env:CARGO_BUILD_JOBS = "$Jobs"
$env:CMAKE_POLICY_VERSION_MINIMUM = "3.5"   # audiopus needs it with a new CMake
if (Get-Command python -ErrorAction SilentlyContinue) { python scripts\release\make_notices.py --check; if ($LASTEXITCODE -ne 0) { throw "the licences are out of date: run scripts/release/make_notices.py" } }
function Run([string]$what) { if ($LASTEXITCODE -ne 0) { throw "$what failed ($LASTEXITCODE)" } }

cmd /c "cargo build -p farder-server --release 2>&1"; Run "server build"
$triple = ((rustc -vV) | Select-String '^host:').ToString().Split(' ')[1]
Copy-Item "target\release\farder-server.exe" "client\src-tauri\binaries\farder-server-$triple.exe" -Force

$bundle = "client\src-tauri\target\release\bundle\nsis"
if (Test-Path $bundle) { Remove-Item "$bundle\*-setup.exe*" }
$env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content -Raw $KeyFile).Trim()
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = if ($PasswordFile) { (Get-Content -Raw $PasswordFile).Trim() } else { "" }
try {
    Push-Location client
    $more = if ($Config) { "--config `"$((Resolve-Path $Config).Path)`"" } else { "" }
    cmd /c "npm run tauri -- build --bundles nsis $more 2>&1"; Run "installer build"
} finally {
    Pop-Location
    $env:TAURI_SIGNING_PRIVATE_KEY = $null; $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $null
}
New-Item -ItemType Directory -Force $Out | Out-Null
$made = @(Get-ChildItem "$bundle\*-setup.exe")
if ($made.Count -ne 1 -or -not (Test-Path "$($made[0].FullName).sig")) { throw "expected one signed installer in $bundle" }
Copy-Item "$($made[0].FullName)*" $Out -Force
Write-Host "INSTALLER OK $(Join-Path $Out $made[0].Name)"
