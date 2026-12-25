# Which screen may test windows use right now? Prints one word, or throws when there is none:
#   second   two or more screens are on: the one that is not the main one
#   only     one screen is on, and it is the one the person set aside for tests. Windows calls it the main one only
#            because the other is off. Named by its model in FARDER_TEST_SCREEN (say VG27A), so a run never mistakes
#            the big screen for it; and nobody has used the PC for ten minutes, as they would be looking at it.
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class FarderIdle {
  [StructLayout(LayoutKind.Sequential)] struct L { public uint size, tick; }
  [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref L l);
  public static uint Seconds() { var l = new L(); l.size = 8; GetLastInputInfo(ref l); return unchecked((uint)Environment.TickCount - l.tick) / 1000; }
}
"@
if (@([System.Windows.Forms.Screen]::AllScreens).Count -gt 1) { return "second" }
if (-not $env:FARDER_TEST_SCREEN) { throw "no second monitor: tests never open windows on the main one" }
$on = @(Get-CimInstance -Namespace root\wmi WmiMonitorID | Where-Object Active | ForEach-Object { -join ($_.UserFriendlyName | Where-Object { $_ } | ForEach-Object { [char]$_ }) })
if ($on.Count -ne 1 -or $on[0] -ne $env:FARDER_TEST_SCREEN) { throw "the screen that is on is '$($on -join ', ')', not the test screen '$env:FARDER_TEST_SCREEN'" }
if ([FarderIdle]::Seconds() -lt 600) { throw "somebody is using the PC and the test screen is the only one on" }
return "only"
