# The loudness limit for the windows of other services (client/src-tauri/src/site_sound.rs), on the real speakers with a VERY
# quiet tone. Two things: does the limit hold, and does the window's volume in Windows come back whatever ends Farder?
# Run it after every change of site_sound.rs. Not part of run-selftest.ps1: it needs the real sound output and 10 minutes.
#   .\scripts\selftest\site-sound\ways-to-end.ps1 [-Only quit,kill,...]
param([string[]]$Only = @("outputs", "limit", "toggle", "account", "long", "quit", "kill", "tree", "windows-first", "everything", "audio-crash"))
$Only = $Only | % { $_ -split "," }
$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)); $x = "$repo\client\src-tauri\target\debug\farder-client.exe"
$D = Join-Path $env:USERPROFILE "farder-sound-data"; $D2 = "$D-2"; $bad = 0
$env:CARGO_TARGET_DIR = "$repo\target\sound-meter"
cmd /c "cargo build -q -j 2 --manifest-path `"$PSScriptRoot\meter\Cargo.toml`" 2>nul"; if ($LASTEXITCODE) { throw "the meter does not build" }
$meter = "$repo\target\sound-meter\debug\sound-meter.exe"
$env:FARDER_TEST_MONITOR = & "$repo\scripts\selftest\test-screen.ps1"
$env:FARDER_AUDIO_BACKEND = "mock"; $env:FARDER_TEST_WEB_DISCORD = "http://127.0.0.1:18391/"; $env:FARDER_OWN_WEB_FOLDERS = "1"
function say($ok, $t) { if ($ok) { "PASS $t" } else { $script:bad++; "FAIL $t" } }
function go($dir, $db, $port) {
  $env:FARDER_DATA = $dir; $env:WEBVIEW2_USER_DATA_FOLDER = "$dir\webview"; $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$port"
  $to = $dir; if (Test-Path "$dir\active-account") { $to = "$dir\accounts\" + (Get-Content "$dir\active-account") }
  [IO.File]::WriteAllText("$to\settings.json", '{"start_minimized":true,"close_to_tray":false,"audio_master_volume":1.0,"audio_max_db":' + $db + ',"web_chats":{"enabled":true}}')
  $script:started += (Start-Process $x -PassThru -NoNewWindow -RedirectStandardError "$dir\err.log" -RedirectStandardOutput "$dir\out.log"); $script:started[-1] }
# Everything of these two data folders, and this build's guards. Nothing else.
function mine { $ids = @($script:started | % { $_.Id }); Get-CimInstance Win32_Process | ? { ($_.Name -eq 'msedgewebview2.exe' -and ($_.CommandLine -like "*$D*" -or $_.CommandLine -like '*farder-sound-repair*')) -or ($_.Name -eq 'farder-client.exe' -and ($ids -contains $_.ProcessId -or ($_.ExecutablePath -eq $x -and $_.CommandLine -like '*--sound-guard*'))) } }
function guards { @(mine | ? { $_.CommandLine -like '*--sound-guard*' }).Count }
function site { mine | ? { $_.CommandLine -like '*web-discord*' } }
function volumes($of) { $ids = @($of | % { $_.ProcessId }); @(& $meter list | % { $p = $_ -split ' '; if ($p[0] -eq 'webview' -and $ids -contains [int]$p[1]) { [double]::Parse($p[2], [Globalization.CultureInfo]::InvariantCulture) } }) }
function clear2 { mine | % { Stop-Process -Id $_.ProcessId -Force -EA SilentlyContinue }; Start-Sleep 2; foreach ($f in $D, $D2) { Remove-Item -Recurse -Force $f -EA SilentlyContinue; New-Item -ItemType Directory -Force $f | Out-Null }; $script:started = @() }
# What a program that starts now begins with: another Farder, without a limit.
function newcomer($what) { $q = go $D2 0 9342; Start-Sleep 12; $v = volumes (mine | ? { $_.CommandLine -like "*$D2*" }); say ($v.Count -gt 0 -and ($v | ? { $_ -lt 0.9 }).Count -eq 0) "${what}: a program that starts then has its normal volume ($($v -join ', '))"
  mine | ? { $_.CommandLine -like "*$D2*" -or $_.ProcessId -eq $q.Id } | % { Stop-Process -Id $_.ProcessId -Force -EA SilentlyContinue } }
function limited($p, $what) { $m = & $meter peak $p.Id; $v = volumes (site); $n = [double]::Parse(($m -split ' ')[1], [Globalization.CultureInfo]::InvariantCulture); say ($n -gt 0.0095 -and $n -lt 0.0102 -and $v -contains 0.001) "${what}: bursts of 0.05 come out at the limit of 0.01 ($m)" }
$node = Start-Process node -ArgumentList "`"$PSScriptRoot\page.mjs`"" -PassThru -WindowStyle Hidden
$started = @()
try {
  foreach ($w in $Only) {
    if ($w -eq "outputs") { & $meter outputs | % { if ($_ -like "FAIL*") { $bad++ }; $_ }; continue }
    clear2
    if ($w -eq "account") { New-Item -ItemType Directory "$D\accounts\0123456789abcdef" | Out-Null; [IO.File]::WriteAllText("$D\active-account", "0123456789abcdef") }
    $p = go $D -40 9341; Start-Sleep 13
    switch ($w) {
      "limit" { limited $p "the limit" }
      "account" { limited $p "a second account" }
      "toggle" { node "$PSScriptRoot\invoke.mjs" 9341 5; Start-Sleep 2; $n = guards; say ($n -eq 1) "switched off and on five times: $n guard"; limited $p "and still" }
      "long" { newcomer "15 s into a call"; Start-Sleep 130; newcomer "3 minutes into a call"; limited $p "3 minutes into a call" }
      "quit" { & "$PSScriptRoot\quit.ps1" $p.Id | Out-Null; say $p.HasExited "closed the normal way" }
      "kill" { Stop-Process -Id $p.Id -Force }
      "tree" { taskkill /T /F /PID $p.Id | Out-Null }
      "windows-first" { site | % { Stop-Process -Id $_.ProcessId -Force -EA SilentlyContinue }; Stop-Process -Id $p.Id -Force }
      "everything" { mine | % { Stop-Process -Id $_.ProcessId -Force -EA SilentlyContinue } }
      "audio-crash" { site | ? { $_.CommandLine -like '*AudioService*' } | % { Stop-Process -Id $_.ProcessId -Force }; Start-Sleep 12; newcomer "the sound of the window crashed"; Stop-Process -Id $p.Id -Force }
    }
    if ($w -in "limit", "account", "toggle", "long") { Stop-Process -Id $p.Id -Force }
    if ($w -eq "everything") { "     (nobody was left to repair it: the next start of Farder does)"; $p = go $D 0 9341; Start-Sleep 20; Stop-Process -Id $p.Id -Force }
    Start-Sleep 12
    $left = @(mine).Count; say ($left -eq 0 -and -not (Test-Path "$D\sound-hushed")) "${w}: 12 s later nothing is left behind ($left programs)"
    newcomer $w
  }
} finally { clear2; Remove-Item -Recurse -Force $D, $D2 -EA SilentlyContinue; Stop-Process -Id $node.Id -Force -EA SilentlyContinue }
if ($bad) { "SITE-SOUND FAILED: $bad" } else { "SITE-SOUND PASSED" }
