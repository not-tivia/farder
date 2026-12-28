# Builds two versions of a TEST Farder (its own name, key, address and data folder) and runs update-test.mjs on them.
#   .\scripts\selftest\update-test.ps1 [-Root <folder>] [-SkipBuild | -BuildOnly] [-UnsignedVersion]
# -UnsignedVersion builds them WITHOUT requireSignedVersion: then exactly the "names no version" check must FAIL.
param([string]$Root = (Join-Path $env:USERPROFILE "farder-update-test"), [switch]$SkipBuild, [switch]$BuildOnly, [switch]$UnsignedVersion)
$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$tauri = Join-Path $repo "client\node_modules\.bin\tauri.cmd"
if (-not $SkipBuild) {
    New-Item -ItemType Directory -Force $Root | Out-Null
    foreach ($k in "test", "wrong") { cmd /c "`"$tauri`" signer generate --ci -f -p test -w `"$Root\$k.key`" 2>&1" | Out-Null }
    [IO.File]::WriteAllText("$Root\password.txt", "test")
    $env:FARDER_BUILD_TEST_DATA = Join-Path $Root "data"
    foreach ($v in "0.1.0", "0.2.0") {
        $conf = @{ productName = "Farder Update Test"; identifier = "com.farder.updatetest"; version = $v
            plugins = @{ "deep-link" = @{ desktop = @{ schemes = @("farder-update-test") } }; updater = @{ endpoints = @("http://127.0.0.1:8977/latest.json"); pubkey = (Get-Content -Raw "$Root\test.key.pub").Trim()
                dangerousInsecureTransportProtocol = $true; requireSignedVersion = (-not $UnsignedVersion); windows = @{ installMode = "quiet" } } } }
        [IO.File]::WriteAllText("$Root\$v.json", ($conf | ConvertTo-Json -Depth 6))
        & (Join-Path $repo "scripts\release\build-installer.ps1") -KeyFile "$Root\test.key" -PasswordFile "$Root\password.txt" -Config "$Root\$v.json" -Out $Root
    }
    $env:FARDER_BUILD_TEST_DATA = $null
    # The new version again, properly signed for 0.2.0 but with a key this app does not know.
    $new = "$Root\Farder Update Test_0.2.0_x64-setup.exe"
    Copy-Item "$new.sig" "$new.keep"
    cmd /c "`"$tauri`" signer sign -f `"$Root\wrong.key`" -p test --app-version 0.2.0 `"$new`" 2>&1" | Out-Null
    # The old version signed with the right key, the way older tools did it: without saying which version it is.
    $old = "$Root\Farder Update Test_0.1.0_x64-setup.exe"
    Copy-Item "$old.sig" "$old.keep"
    cmd /c "`"$tauri`" signer sign -f `"$Root\test.key`" -p test `"$old`" 2>&1" | Out-Null
    Move-Item -Force "$old.sig" "$Root\no-version.sig"; Move-Item -Force "$old.keep" "$old.sig"
    Move-Item -Force "$new.sig" "$Root\wrong-key.sig"; Move-Item -Force "$new.keep" "$new.sig"
}
if ($BuildOnly) { exit 0 }
foreach ($d in "data", "webview") { if (Test-Path "$Root\$d") { Remove-Item -Recurse -Force "$Root\$d" } }
node (Join-Path $PSScriptRoot "update-test.mjs") $Root
exit $LASTEXITCODE
