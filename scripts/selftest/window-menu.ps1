# The menu bar of one of the test apps' windows, without the mouse: prints the text of item -Item, and with -Click chooses it
# (the message Windows itself sends). -Close closes the window as its X does. -Pids limits it to the test apps; -Title is the start of the window's title.
param([Parameter(Mandatory)][string]$DataRoot, [Parameter(Mandatory)][string]$Title, [int]$Item = 0, [switch]$Click, [switch]$Close)
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class FarderMenu {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern IntPtr GetMenu(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetMenuItemID(IntPtr m, int pos);
  [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr m, uint pos, uint f);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetMenuString(IntPtr m, uint pos, StringBuilder s, int n, uint f);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
  public static string Do(uint[] pids, string title, int item, bool click, bool close) {
    string found = "NO WINDOW";
    EnumWindows((h, _) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (Array.IndexOf(pids, p) < 0 || !IsWindowVisible(h)) return true;
      var t = new StringBuilder(300); GetWindowText(h, t, 300);
      if (!t.ToString().StartsWith(title)) return true;
      if (close) { PostMessage(h, 0x10, IntPtr.Zero, IntPtr.Zero); found = "closed"; return false; }
      IntPtr m = GetMenu(h); if (m == IntPtr.Zero) { found = "NO MENU"; return true; }
      var s = new StringBuilder(300); GetMenuString(m, (uint)item, s, 300, 0x400);
      bool on = (GetMenuState(m, (uint)item, 0x400) & 3) == 0;
      if (click && on) PostMessage(h, 0x111, (IntPtr)GetMenuItemID(m, item), IntPtr.Zero);
      found = (on ? "on: " : "off: ") + s; return false; }, IntPtr.Zero);
    return found;
  }
}
"@
[FarderMenu]::Do([uint32[]]@(Get-Content (Join-Path $DataRoot "pids.txt")), $Title, $Item, [bool]$Click, [bool]$Close)
