# A "game" for the test: a small window program that this script makes, put where Steam would install a game, with the note Steam
# keeps about each one. Prints its process id. It opens at -X,-Y (on the test screen) and never takes the keyboard.
# It must be a window of its own (not ShowInTaskbar = false, which hides an owner behind it): Windows records no other.
param([Parameter(Mandatory)][string]$Root, [Parameter(Mandatory)][string]$Name, [int]$X, [int]$Y)
$apps = Join-Path $Root 'steamapps'; $dir = Join-Path $apps 'common\StandIn'; $exe = Join-Path $dir 'StandIn.exe'
New-Item -ItemType Directory -Force $dir | Out-Null
Set-Content (Join-Path $apps 'appmanifest_1.acf') "`"AppState`"`n{`n`t`"appid`"`t`t`"1`"`n`t`"name`"`t`t`"$Name`"`n`t`"installdir`"`t`t`"StandIn`"`n}" -Encoding utf8
if (-not (Test-Path $exe)) {
  Add-Type -OutputType WindowsApplication -OutputAssembly $exe -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @"
using System; using System.Windows.Forms;
class Quiet : Form {
  protected override bool ShowWithoutActivation { get { return true; } }
  protected override CreateParams CreateParams { get { var p = base.CreateParams; p.ExStyle |= 0x08000000; return p; } }
  [STAThread] static void Main(string[] a) {
    Application.Run(new Quiet { Text = "Farder test game", StartPosition = FormStartPosition.Manual, Left = int.Parse(a[0]), Top = int.Parse(a[1]), Width = 260, Height = 120 });
  }
}
"@
}
(Start-Process $exe -ArgumentList $X, $Y -PassThru).Id
