# One command for the whole automatic self-test (after build-windows.ps1 has run):
#   .\scripts\selftest\run-selftest.ps1
# Starts two fresh throwaway clients on the second monitor, runs the first-run chat
# scenario, quits and relaunches them with the same data, runs the relaunch scenario,
# and stops them. Results and screenshots land in <DataRoot>\results and \shots.
param([string]$DataRoot = (Join-Path $env:USERPROFILE "farder-selftest-data"))
$here = $PSScriptRoot
$root = Split-Path -Parent (Split-Path -Parent $here)
$env:SHOTS = Join-Path $DataRoot "shots"
$env:STATE = Join-Path $DataRoot "state.json"
Set-Location $root
$bad = 0
$began = Get-Date
# A screen that goes off ends the test apps (watch-monitor.ps1); nothing after that means anything.
function Assert-Screens {
    $l = Join-Path $DataRoot "watch-monitor.log"
    $gone = if (Test-Path $l) { Select-String -Path $l -Pattern "^SCREENS" | Select-Object -First 1 }
    if ($gone) { & "$here\stop-pair.ps1" -DataRoot $DataRoot | Out-Null; Write-Host "SELF-TEST STOPPED: $($gone.Line). Run it again."; exit 2 }
}
& "$here\stop-pair.ps1" -DataRoot $DataRoot | Out-Null
Remove-Item (Join-Path $DataRoot "watch-monitor.log") -ErrorAction SilentlyContinue
& "$here\start-pair.ps1" -DataRoot $DataRoot -Fresh | Out-Null
$env:DATAROOT = $DataRoot
$env:RESULTS = Join-Path $DataRoot "results-core.json"
Assert-Screens; node "$here\driver.mjs" core; if ($LASTEXITCODE -ne 0) { $bad++ }
$env:RESULTS = Join-Path $DataRoot "results-dm.json"
Assert-Screens; node "$here\driver.mjs" dm; if ($LASTEXITCODE -ne 0) { $bad++ }
$env:RESULTS = Join-Path $DataRoot "results-buddy.json"
Assert-Screens; node "$here\driver.mjs" buddy; if ($LASTEXITCODE -ne 0) { $bad++ }
$env:RESULTS = Join-Path $DataRoot "results-edit.json"
Assert-Screens; node "$here\driver.mjs" edit; if ($LASTEXITCODE -ne 0) { $bad++ }
$env:RESULTS = Join-Path $DataRoot "results-direct.json"
Assert-Screens; node "$here\driver.mjs" direct; if ($LASTEXITCODE -ne 0) { $bad++ }
foreach ($extra in @("connectors", "web-chat", "unread", "popup", "attach", "safety", "garble", "admin-garble", "powers", "voice", "program", "marks", "spoiler", "find", "helpers", "forum", "rules", "polls", "giveaways", "counting", "games", "levels", "phone", "popup-size", "strip", "sound", "everyday", "threads", "web-link", "names", "accounts", "report", "groups", "forward", "livegap", "dropped", "wishes", "keyboard", "account-setup", "themes", "messenger")) {
    $env:RESULTS = Join-Path $DataRoot "results-$extra.json"
    Assert-Screens; node "$here\driver.mjs" $extra; if ($LASTEXITCODE -ne 0) { $bad++ }
}
# Farder starting in messenger mode, with the other person still away.
& "$here\stop-pair.ps1" -DataRoot $DataRoot | Out-Null
& "$here\start-pair.ps1" -DataRoot $DataRoot | Out-Null
$env:RESULTS = Join-Path $DataRoot "results-messenger-relaunch.json"
Assert-Screens; node "$here\driver.mjs" messenger-relaunch; if ($LASTEXITCODE -ne 0) { $bad++ }
& "$here\stop-pair.ps1" -DataRoot $DataRoot | Out-Null
& "$here\start-pair.ps1" -DataRoot $DataRoot | Out-Null
# B starts while the computer with its servers is still off.
$env:DATAROOT = $DataRoot
$env:RESULTS = Join-Path $DataRoot "results-offline-prepare.json"
& "$here\stop-pair.ps1" -DataRoot $DataRoot | Out-Null
node "$here\driver.mjs" offline-prepare; if ($LASTEXITCODE -ne 0) { $bad++ }
& "$here\start-pair.ps1" -DataRoot $DataRoot | Out-Null
$env:RESULTS = Join-Path $DataRoot "results-offline-start.json"
Assert-Screens; node "$here\driver.mjs" offline-start; if ($LASTEXITCODE -ne 0) { $bad++ }
& "$here\stop-pair.ps1" -DataRoot $DataRoot | Out-Null
& "$here\start-pair.ps1" -DataRoot $DataRoot | Out-Null
$env:RESULTS = Join-Path $DataRoot "results-relaunch.json"
Assert-Screens; node "$here\driver.mjs" relaunch; if ($LASTEXITCODE -ne 0) { $bad++ }
$env:RESULTS = Join-Path $DataRoot "results-direct-relaunch.json"
Assert-Screens; node "$here\driver.mjs" direct-relaunch; if ($LASTEXITCODE -ne 0) { $bad++ }
# Last, because it hides B's window to the tray and nothing here clicks the tray back.
$env:DATAROOT = $DataRoot
$env:RESULTS = Join-Path $DataRoot "results-tray.json"
Assert-Screens; node "$here\driver.mjs" tray; if ($LASTEXITCODE -ne 0) { $bad++ }
& "$here\stop-pair.ps1" -DataRoot $DataRoot | Out-Null
# B on a new computer: only the server and B's authenticator app and words are left.
Start-Sleep -Seconds 3
Remove-Item -Recurse -Force (Join-Path $DataRoot "b")
& "$here\start-pair.ps1" -DataRoot $DataRoot | Out-Null
$env:RESULTS = Join-Path $DataRoot "results-account-restore.json"
Assert-Screens; node "$here\driver.mjs" account-restore; if ($LASTEXITCODE -ne 0) { $bad++ }
& "$here\stop-pair.ps1" -DataRoot $DataRoot | Out-Null
Assert-Screens
# Every window must have stayed on the second monitor (watch-monitor.ps1 looked the whole time).
$log = Join-Path $DataRoot "watch-monitor.log"
if (-not (Test-Path $log)) { Write-Host "FAIL  monitor watcher left no log"; $bad++ }
else {
    $wrong = @(Select-String -Path $log -Pattern "^WRONG")
    if ($wrong) { $wrong | ForEach-Object { Write-Host "FAIL  $($_.Line)" }; $bad++ }
    elseif (Select-String -Path $log -Pattern "^watching, screen: only") { Write-Host "NOTE  only the test screen was on: staying off the main monitor was not checked" }
    else { Write-Host "PASS  no test window touched the main monitor" }
    Select-String -Path $log -Pattern "^(FOCUS|SEEN)" | ForEach-Object { Write-Host "      $($_.Line)" }
}
# A crash while the app ends goes unnoticed by every scenario above, but Windows writes it down.
$crash = @(Get-WinEvent -FilterHashtable @{ LogName = "Application"; ProviderName = "Application Error"; StartTime = $began } -ErrorAction SilentlyContinue | Where-Object { $_.Message.Contains("$root\") })
if ($crash) { $crash | ForEach-Object { Write-Host "FAIL  a test app crashed at $($_.TimeCreated): $(($_.Message -split "`n")[1].Trim())" }; $bad++ }
else { Write-Host "PASS  no test app crashed" }
if ($bad) { Write-Host "SELF-TEST FAILED ($bad scenario(s))"; exit 1 } else { Write-Host "SELF-TEST PASSED" }
