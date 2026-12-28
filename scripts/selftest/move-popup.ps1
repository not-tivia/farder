# Moves the second test app's pop-up window (or the one with this title) to the middle left of the screen it is on, without the mouse and
# without activating it. With -Look nothing is moved: it says whether the window is on the screen and lets clicks through.
param([Parameter(Mandatory)][string]$DataRoot, [string]$Title = "Farder notification", [switch]$Look)
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class FarderMove {
  public struct R { public int l, t, r, b; }
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int hh, uint flags);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  public static IntPtr Find(uint pid, string title) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, _) => { uint p; GetWindowThreadProcessId(h, out p); var s = new StringBuilder(100); GetWindowText(h, s, 100);
      if (p == pid && IsWindowVisible(h) && s.ToString() == title) { found = h; return false; } return true; }, IntPtr.Zero);
    return found;
  }
}
"@
[FarderMove]::SetProcessDPIAware() | Out-Null
$h = [FarderMove]::Find([uint32]@(Get-Content (Join-Path $DataRoot "pids.txt"))[1], $Title)
# WS_EX_TRANSPARENT 0x20, WS_EX_NOACTIVATE 0x8000000
if ($Look) { $s = if ($h -eq [IntPtr]::Zero) { 0 } else { [FarderMove]::GetWindowLong($h, -20) }; "{""shown"":$(([bool]($h -ne [IntPtr]::Zero)).ToString().ToLower()),""through"":$(([bool]($s -band 0x20)).ToString().ToLower()),""quiet"":$(([bool]($s -band 0x8000000)).ToString().ToLower())}"; return }
if ($h -eq [IntPtr]::Zero) { throw "no visible pop-up window" }
$b = [System.Windows.Forms.Screen]::FromHandle($h).Bounds
$x = $b.X + 60; $y = $b.Y + [int]($b.Height * 0.3)
# SWP_NOSIZE 1 | SWP_NOZORDER 4 | SWP_NOACTIVATE 0x10
[FarderMove]::SetWindowPos($h, [IntPtr]::Zero, $x, $y, 0, 0, 0x15) | Out-Null
"{""x"":$x,""y"":$y}"
