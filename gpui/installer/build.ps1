# 설치 파일 만들기: release 빌드 후 NSIS로 묶는다.
# NSIS는 installer\tools\nsis 에 둔다 (git에는 올리지 않는다).
# 결과: ..\dist\ToyTerm_<버전>_x64-setup.exe (gpui\dist)
$ErrorActionPreference = 'Stop'
$app = Split-Path $PSScriptRoot -Parent
$makensis = Join-Path $PSScriptRoot 'tools\nsis\makensis.exe'
if (-not (Test-Path $makensis)) {
    throw "makensis.exe가 없습니다: $makensis`nNSIS 3.x zip을 https://nsis.sourceforge.io/Download 에서 받아 installer\tools\nsis 에 풀어 주세요 (그 폴더 바로 아래에 makensis.exe가 오게)."
}

Push-Location $app
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'cargo build 실패' }
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
    $out = Join-Path $app "dist\ToyTerm_${version}_x64-setup.exe"
    New-Item -ItemType Directory -Force (Split-Path $out) | Out-Null
    & $makensis /V2 "/DVERSION=$version" "/DEXE=$app\target\release\gpui-app.exe" "/DOUTFILE=$out" "$PSScriptRoot\toyterm.nsi"
    if ($LASTEXITCODE -ne 0) { throw 'makensis 실패' }
    Get-Item $out | Select-Object Name, Length
} finally {
    Pop-Location
}
