# Takes the icon next to the clock away of apps that are about to be ended by force. Windows only notices by itself that such an
# icon belongs to nobody once the mouse passes over it, so every test run used to leave one behind.
#   . drop-tray-icon.ps1; Remove-TrayIcon <process id>
if (-not ("TrayIcon.Drop" -as [type])) {
Add-Type -Namespace TrayIcon -Name Drop -UsingNamespace System.Text -MemberDefinition @'
[StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Data {
  public int size; public IntPtr window; public uint id, flags, message; public IntPtr icon;
  [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string tip; public uint state, stateMask;
  [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string info; public uint version;
  [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string title; public uint infoFlags; public Guid guid; public IntPtr balloon; }
[DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern bool Shell_NotifyIconW(uint what, ref Data d);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, string cls, string title);
[DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
public static int Of(uint pid) {
  int gone = 0; IntPtr w = IntPtr.Zero;
  while ((w = FindWindowExW(IntPtr.Zero, w, "tray_icon_app", null)) != IntPtr.Zero) {
    uint owner; GetWindowThreadProcessId(w, out owner); if (owner != pid) continue;
    for (uint id = 0; id < 8; id++) { Data d = new Data(); d.size = Marshal.SizeOf(d); d.window = w; d.id = id; if (Shell_NotifyIconW(2, ref d)) gone++; }
  }
  return gone;
}
'@
}
function Remove-TrayIcon([int]$Id) { [TrayIcon.Drop]::Of([uint32]$Id) }
