param($id)
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class Q { delegate bool P(IntPtr h, IntPtr l);
 [DllImport("user32.dll")] static extern bool EnumWindows(P p, IntPtr l); [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n); [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
 public static int Go(uint id) { int n = 0; EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); var s = new StringBuilder(99); GetWindowText(h, s, 99); if (p == id && s.ToString() == "Farder") { PostMessage(h, 0x10, IntPtr.Zero, IntPtr.Zero); n++; } return true; }, IntPtr.Zero); return n; } }
"@
"  asked " + [Q]::Go($id) + " window(s) to close"; Start-Sleep 3; "  ended by itself: " + (-not (Get-Process -Id $id -EA SilentlyContinue))
