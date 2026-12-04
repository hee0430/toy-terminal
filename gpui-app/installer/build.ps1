# 설치 파일 만들기: release 빌드 후 NSIS(Tauri가 받아 둔 것)로 묶는다.
# 결과: ..\..\dist-portable\ToyTerm_<버전>_x64-setup.exe
$ErrorActionPreference = 'Stop'
$app = Split-Path $PSScriptRoot -Parent
$makensis = Join-Path $env:LOCALAPPDATA 'tauri\NSIS\makensis.exe'
if (-not (Test-Path $makensis)) { throw "makensis.exe가 없습니다: $makensis" }

Push-Location $app
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'cargo build 실패' }
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
    $out = Join-Path (Split-Path $app -Parent) "dist-portable\ToyTerm_${version}_x64-setup.exe"
    New-Item -ItemType Directory -Force (Split-Path $out) | Out-Null
    & $makensis /V2 "/DVERSION=$version" "/DEXE=$app\target\release\gpui-app.exe" "/DOUTFILE=$out" "$PSScriptRoot\toyterm.nsi"
    if ($LASTEXITCODE -ne 0) { throw 'makensis 실패' }
    Get-Item $out | Select-Object Name, Length
} finally {
    Pop-Location
}
