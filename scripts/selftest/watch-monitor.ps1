# Watches the two test apps and writes down every window of theirs that touches the
# MAIN monitor, ten times a second. Started by start-pair.ps1 before the first window
# opens; ends by itself when stop-pair.ps1 removes pids.txt (or the apps are gone).
# <DataRoot>\watch-monitor.log:
#   SEEN <title>    a kind of window that was looked at (proves the check is not blind)
#   WRONG <title>   that window was on the main monitor
#   SCREENS         a screen went off or came on. Windows then moves the test windows itself, maybe onto the one screen
#                   the person has left, so the test apps are ended at once and the run stops.
#   FOCUS <title>   that window had the keyboard (a note: clicking it does this too)
# With -Which only (test-screen.ps1: the test screen is the only one on) there is no other screen to touch, so no WRONG;
# instead the test apps are ended as soon as somebody uses the PC (also a SCREENS line).
param([Parameter(Mandatory)][string]$DataRoot, [string]$Which = "second")
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class FarderWatch {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int l, t, r, b; }
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern int GetSystemMetrics(int i);
  // How many screens there are, and the size of the main one.
  public static string Screens() { return GetSystemMetrics(80) + " screens, main " + GetSystemMetrics(0) + "x" + GetSystemMetrics(1); }
  [StructLayout(LayoutKind.Sequential)] struct L { public uint size, tick; }
  [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref L l);
  public static uint LastInput() { var l = new L(); l.size = 8; GetLastInputInfo(ref l); return l.tick; }
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  // "kind|title|rect" for each visible window of these processes.
  public static List<string> Look(uint[] pids, int l, int t, int r, int b) {
    var o = new List<string>(); IntPtr fg = GetForegroundWindow();
    EnumWindows((h, _) => {
      uint p; GetWindowThreadProcessId(h, out p);
      R w; if (Array.IndexOf(pids, p) < 0 || !IsWindowVisible(h) || IsIconic(h) || !GetWindowRect(h, out w) || w.r - w.l < 2 || w.b - w.t < 2) return true;
      // Two helpers without a picture, see-through and click-through at 0,0: the window framework's own, and the one of the
      // "only one Farder" lock (tauri-plugin-single-instance; the self-test's A has the lock). Nobody can see them.
      var c = new StringBuilder(200); GetClassName(h, c, 200); string cn = c.ToString();
      // No class at all: the window ended between two of these questions, so there is nothing left to look at.
      if (cn.Length == 0) return true;
      if (cn == "Tao Thread Event Target" || cn == "com.farder.app-sic") return true;
      var s = new StringBuilder(200); GetWindowText(h, s, 200);
      string at = "|" + s + "|" + w.l + "," + w.t + " " + (w.r - w.l) + "x" + (w.b - w.t);
      o.Add("SEEN" + at);
      // Eight pixels of slack: a window at the very edge has an invisible border that reaches over it.
      if (w.l < r - 8 && w.r > l + 8 && w.t < b - 8 && w.b > t + 8) o.Add("WRONG" + at);
      if (h == fg) o.Add("FOCUS" + at);
      return true; }, IntPtr.Zero);
    return o;
  }
}
"@
[FarderWatch]::SetProcessDPIAware() | Out-Null
$m = ([System.Windows.Forms.Screen]::AllScreens | Where-Object Primary | Select-Object -First 1).Bounds
if ($Which -eq "only") { $m = New-Object System.Drawing.Rectangle(-99999, -99999, 0, 0) }
$file = Join-Path $DataRoot "pids.txt"
$log = Join-Path $DataRoot "watch-monitor.log"
$told = @{}
Add-Content $log "watching, screen: $Which, main monitor $($m.X),$($m.Y) $($m.Width)x$($m.Height)"
Set-Content (Join-Path $DataRoot "watch-ready.txt") "ready"
$began = Get-Date
$screens = [FarderWatch]::Screens()
$input0 = [FarderWatch]::LastInput()
while ($true) {
    $ids = @(Get-Content $file -ErrorAction SilentlyContinue)
    $now = [FarderWatch]::Screens()
    if ($Which -eq "only" -and [FarderWatch]::LastInput() -ne $input0) { $now = "somebody is using the PC" }
    if ($now -ne $screens) {
        Add-Content $log "SCREENS were: $screens, now: $now"
        if ($ids.Count) { & (Join-Path $PSScriptRoot "stop-pair.ps1") -DataRoot $DataRoot | Out-Null }
        break
    }
    if ($ids.Count -eq 0) {
        # Not started yet, or stopped.
        if ($told.Count -or ((Get-Date) - $began).TotalSeconds -gt 60) { break }
    } else {
        foreach ($x in [FarderWatch]::Look([uint32[]]$ids, $m.Left, $m.Top, $m.Right, $m.Bottom)) {
            $kind, $title, $at = $x -split '\|', 3
            if (-not $told["$kind$title"]) { $told["$kind$title"] = 1; Add-Content $log "$kind '$title' at $at" }
        }
        if ($told.Count -and -not (Get-Process -Id $ids -ErrorAction SilentlyContinue)) { break }
    }
    Start-Sleep -Milliseconds 100
}
