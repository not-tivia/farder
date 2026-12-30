# A "game" for the test: a small window program that this script makes, put where Steam would install a game, with the note Steam
# keeps about each one. Prints its process id. It opens at -X,-Y (on the test screen) and never takes the keyboard.
# -Sound: it plays a quiet tone for as long as it is open.
# It must be a window of its own (not ShowInTaskbar = false, which hides an owner behind it): Windows records no other.
param([Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)][string]$Name, [int]$X, [int]$Y, [switch]$Sound)
$apps = Join-Path $Root 'steamapps'; $dir = Join-Path $apps 'common\StandIn'; $exe = Join-Path $dir 'StandIn.exe'
New-Item -ItemType Directory -Force $dir | Out-Null
Set-Content (Join-Path $apps 'appmanifest_1.acf') "`"AppState`"`n{`n`t`"appid`"`t`t`"1`"`n`t`"name`"`t`t`"$Name`"`n`t`"installdir`"`t`t`"StandIn`"`n}" -Encoding utf8
if (-not (Test-Path $exe) -or (Get-Item $exe).LastWriteTime -lt (Get-Item $PSCommandPath).LastWriteTime) {
  Add-Type -OutputType WindowsApplication -OutputAssembly $exe -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @"
using System; using System.IO; using System.Windows.Forms;
class Quiet : Form {
  protected override bool ShowWithoutActivation { get { return true; } }
  protected override CreateParams CreateParams { get { var p = base.CreateParams; p.ExStyle |= 0x08000000; return p; } }
  static MemoryStream Tone() {
    var m = new MemoryStream(); var w = new BinaryWriter(m); int n = 48000;
    w.Write("RIFF".ToCharArray()); w.Write(36 + n * 2); w.Write("WAVEfmt ".ToCharArray()); w.Write(16); w.Write((short)1); w.Write((short)1);
    w.Write(48000); w.Write(96000); w.Write((short)2); w.Write((short)16); w.Write("data".ToCharArray()); w.Write(n * 2);
    for (int i = 0; i < n; i++) w.Write((short)(Math.Sin(i * 2 * Math.PI * 440 / 48000) * 900));
    m.Position = 0; return m;
  }
  [STAThread] static void Main(string[] a) {
    if (a.Length > 2) new System.Media.SoundPlayer(Tone()).PlayLooping();
    Application.Run(new Quiet { Text = "Farder test game", StartPosition = FormStartPosition.Manual, Left = int.Parse(a[0]), Top = int.Parse(a[1]), Width = 260, Height = 120 });
  }
}
"@
}
$say = @($X, $Y); if ($Sound) { $say += "sound" }
(Start-Process $exe -ArgumentList $say -PassThru).Id
