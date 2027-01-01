# Starts TWO Farder windows (identity A and identity B) from the self-contained
# build, each with its OWN throwaway data folder and browser profile, and with a
# debugging port open so the self-test driver can click and read them.
#
#   .\scripts\selftest\start-pair.ps1 [-Exe <path>] [-DataRoot <folder>] [-Fresh]
#
# It only ever touches the folders under -DataRoot (default: ~\farder-selftest-data),
# never your real ~\.farder. It writes the process ids it started to
# <DataRoot>\pids.txt so stop-pair.ps1 can end exactly those and nothing else.
param(
    [string]$Exe = (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) "client\src-tauri\target\debug\farder-client.exe"),
    [string]$DataRoot = (Join-Path $env:USERPROFILE "farder-selftest-data"),
    [int]$PortA = 9222,
    [int]$PortB = 9223,
    [switch]$Fresh,
    [switch]$Logs,
    # Which monitor to put the two windows on: "second" (the one that is not the
    # main one, the default), "primary", or "leave" to not move them.
    [ValidateSet("second","primary","leave")][string]$Monitor = "second"
)
$ErrorActionPreference = "Stop"
if (-not (Test-Path $Exe)) { throw "Cannot find $Exe - run build-windows.ps1 first." }
if ($Fresh -and (Test-Path $DataRoot)) { Remove-Item -Recurse -Force $DataRoot }
New-Item -ItemType Directory -Force -Path $DataRoot | Out-Null
$env:FARDER_TEST_MONITOR = ""
if ($Monitor -eq "second") {
    $which = & (Join-Path $PSScriptRoot "test-screen.ps1")   # throws when no screen is free for tests
    # The app itself then opens every window there and never takes the keyboard (test_window.rs) ...
    $env:FARDER_TEST_MONITOR = $which
    # ... and this checks that it really does, from before the first window until stop-pair.ps1.
    $ready = Join-Path $DataRoot "watch-ready.txt"
    Remove-Item $ready, (Join-Path $DataRoot "pids.txt") -ErrorAction SilentlyContinue
    Start-Process powershell.exe -WindowStyle Hidden -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $PSScriptRoot 'watch-monitor.ps1')`" -DataRoot `"$DataRoot`" -Which $which"
    for ($t = 0; $t -lt 60 -and -not (Test-Path $ready); $t++) { Start-Sleep -Milliseconds 250 }
    if (-not (Test-Path $ready)) { throw "the monitor watcher did not start" }
}
# The test build is a console program: started the usual way it also opens a black console window, on the main
# monitor and with the keyboard. CREATE_NO_WINDOW (0x08000000) starts it without one. Nothing is inherited, so a
# launcher started from WSL can return while the apps run.
Add-Type @"
using System; using System.ComponentModel; using System.Runtime.InteropServices;
public static class FarderStart {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct SI { public int cb; public string r, desktop, title; public int x, y, w, h, cw, ch, fill, flags; public short show, cb2; public IntPtr r2, i, o, e; }
  [StructLayout(LayoutKind.Sequential)] struct PI { public IntPtr p, t; public int pid, tid; }
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool CreateProcess(string app, string cmd, IntPtr a, IntPtr b, bool inherit, uint flags, IntPtr env, string dir, ref SI si, out PI pi);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
  public static int Run(string exe, string dir) {
    var si = new SI(); si.cb = Marshal.SizeOf(typeof(SI)); PI pi;
    if (!CreateProcess(exe, null, IntPtr.Zero, IntPtr.Zero, false, 0x08000000, IntPtr.Zero, dir, ref si, out pi)) throw new Win32Exception();
    CloseHandle(pi.p); CloseHandle(pi.t); return pi.pid;
  }
}
"@
$pids = @()
# A runs with the "one Farder per person" lock of a real install, so that the `accounts` scenario hands it over. Not when
# another Farder is open: A would come to that one's window instead of starting.
$lock = -not (Get-Process farder-client -ErrorAction SilentlyContinue)
Write-Host "A holds the one-Farder lock: $lock"
foreach ($who in @(@("a", $PortA), @("b", $PortB))) {
    $name = $who[0]; $port = $who[1]
    $dir = Join-Path $DataRoot $name
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $env:FARDER_DATA = $dir
    $env:FARDER_ONE_COPY = if ($name -eq "a" -and $lock) { "1" } else { $null }
    # Test windows never use the real microphone or speakers: the app's mock audio. Its microphone repeats a sentence said
    # by Windows (a tone would be removed as noise); nothing comes out.
    $env:FARDER_AUDIO_BACKEND = "mock"
    $env:FARDER_MOCK_AUDIO_FILE = Join-Path $dir "mic.wav"
    Add-Type -AssemblyName System.Speech
    $say = New-Object System.Speech.Synthesis.SpeechSynthesizer
    $say.SetOutputToWaveFile($env:FARDER_MOCK_AUDIO_FILE, (New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(48000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)))
    # Each says something else. With the same words, one that is up to half a second behind is an echo to the other's echo
    # removal, which then silences it, now and then.
    if ($name -eq "a") { $say.Speak("my sister bought three green apples and a loaf of bread, but the shop on the corner had no milk left this morning") }
    else { $say.Speak("we are going around the left side of the building now and then we meet everybody at the big yellow door behind the river") }
    $say.Dispose()
    # Nor the real camera: the web view's own pretend one (a green picture with a clock) takes its place, below.
    # "Discord" is a page of the driver on this computer (scenario web-chat), never the real site.
    $env:FARDER_TEST_WEB_DISCORD = "http://127.0.0.1:18391/"
    $env:FARDER_TEST_WEB_MESSENGER = "http://127.0.0.1:18392/"
    $env:FARDER_TEST_SERVICES = "http://127.0.0.1:47991"
    $env:FARDER_TEST_WEB_TELEGRAM = "http://127.0.0.1:18393/"
    $env:FARDER_TEST_WEB_TWITTER = "http://127.0.0.1:18394/"
    $env:FARDER_TEST_WEB_SNAPCHAT = "http://127.0.0.1:18395/"
    $env:FARDER_TEST_WEB_GOOGLE_MESSAGES = "http://127.0.0.1:18396/"
    $env:FARDER_TEST_WEB_TIKTOK = "http://127.0.0.1:18397/"
    $env:FARDER_TEST_SIGNAL = Join-Path $PSScriptRoot "signal-stand-in.mjs"
    $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $dir "webview"
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$port --use-fake-device-for-media-stream"
    # -Logs keeps the app's own log (the [voice], [bridge] ... lines) next to its data, for diagnosing a failure.
    # Off by default: a redirected child keeps the launcher's handles, so a launcher started from WSL never
    # returns while the windows are open (it hung ubuntu-suite.sh for 48 minutes on 2026-11-29).
    if ($Logs) {
        $id = (Start-Process -FilePath $Exe -WorkingDirectory (Split-Path $Exe) -PassThru -NoNewWindow -RedirectStandardError (Join-Path $dir "app-stderr.log") -RedirectStandardOutput (Join-Path $dir "app-stdout.log")).Id
    } else {
        $id = [FarderStart]::Run($Exe, (Split-Path $Exe))
    }
    $pids += $id
    # At once: the watcher follows this file. It reads it ten times a second, and Windows refuses to write during a read.
    for ($t = 1; ; $t++) { try { $pids | Set-Content (Join-Path $DataRoot "pids.txt") -ErrorAction Stop; break } catch { if ($t -ge 20) { throw }; Start-Sleep -Milliseconds 50 } }
    Write-Host "identity $name : pid $id, data $dir, debug port $port"
}

# Put the two windows side by side on the chosen monitor (see place-pair.ps1).
# The app puts itself at its default spot while it finishes starting, so move
# them once it has settled, and check the move held.
if ($Monitor -ne "leave") {
    Start-Sleep -Seconds 12
    $to = if ($which -eq "only") { "primary" } else { $Monitor }
    & (Join-Path $PSScriptRoot "place-pair.ps1") -DataRoot $DataRoot -Monitor $to
    Start-Sleep -Seconds 4
    & (Join-Path $PSScriptRoot "place-pair.ps1") -DataRoot $DataRoot -Monitor $to
}
