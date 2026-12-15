# 릴리즈 올리기: 설치 파일을 만들고, 서명하고, latest.json을 만들어 GitHub 릴리즈에 올린다.
#   .\installer\publish.ps1 -Notes "변경 내용"          (확인 질문 없이: -Yes)
# 서명 키는 installer\keys\toyterm.key (git에 올리지 않는 폴더, 기존 앱과 같은 키, 환경변수 TOYTERM_SIGNING_KEY_PATH로 바꿀 수 있다).
# 서명은 저장소의 tools\signer(Rust)로 한다. 처음 한 번 빌드하며 crates.io에 접속한다.
# 암호는 이 창에서 직접 입력하고 어디에도 저장하지 않는다. 태그 v<버전>은 origin/main 기준으로 만들어지므로
# 이 버전의 코드가 main에 올라가 있어야 한다.
param([string]$Notes = '', [switch]$Yes)
$ErrorActionPreference = 'Stop'
# 이 저장소 소유 계정(hee0430)으로 gh를 실행한다. gh의 활성 계정은 PC 전체 설정이라 다른 계정이 활성일 수 있다.
# 토큰은 이 실행의 환경변수로만 쓰고 어디에도 저장하지 않는다.
$ghToken = (gh auth token --user hee0430 2>$null)
if (-not $ghToken) { throw 'gh에 hee0430 계정이 로그인돼 있지 않습니다: gh auth login' }
$env:GH_TOKEN = $ghToken
$app = Split-Path $PSScriptRoot -Parent
$root = Split-Path $app -Parent
# 서명 도구(tools\signer)를 빌드한다. 반드시 그 폴더에서 빌드한다: gpui\.cargo(오프라인 vendor 설정)와 rust-toolchain이 적용되면 안 된다.
$signerDir = Join-Path $root 'tools\signer'
Push-Location $signerDir
try { cargo build --release; if ($LASTEXITCODE -ne 0) { throw '서명 도구(tools\signer) 빌드에 실패했습니다.' } } finally { Pop-Location }
$signer = Join-Path $signerDir 'target\release\signer.exe'

# 0. 서명 키 암호 확인. 빌드가 몇 분 걸리므로 틀린 암호를 빌드 뒤에야 알지 않도록, 먼저 묻고 작은 파일에 서명해 본다 (3번까지).
$key = if ($env:TOYTERM_SIGNING_KEY_PATH) { $env:TOYTERM_SIGNING_KEY_PATH } else { Join-Path $PSScriptRoot 'keys\toyterm.key' }
if (-not (Test-Path $key)) { throw "서명 키가 없습니다: $key" }
if (-not (Test-Path "$key.pub")) { throw "공개 키가 없습니다: $key.pub (서명 검증에 씁니다)" }
$plain = $null
for ($attempt = 1; $attempt -le 3; $attempt++) {
    $secure = Read-Host '서명 키 암호 (없으면 Enter)' -AsSecureString
    $pw = [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure))
    $check = Join-Path ([IO.Path]::GetTempPath()) "toyterm-sign-check-$PID.txt"
    Set-Content -Path $check -Value 'check'
    $env:TOYTERM_SIGNING_KEY_PATH = $key
    $env:TOYTERM_SIGNING_KEY_PASSWORD = $pw
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue' # 5.1은 네이티브 명령의 stderr를 오류로 취급하므로
    try { $out = & $signer sign $check 2>&1 | Out-String; $ok = ($LASTEXITCODE -eq 0) }
    finally {
        $ErrorActionPreference = $prevEap
        Remove-Item Env:TOYTERM_SIGNING_KEY_PASSWORD -ErrorAction SilentlyContinue
        Remove-Item $check, "$check.sig" -ErrorAction SilentlyContinue
    }
    if ($ok) { $plain = $pw; Write-Host '암호 확인됨.'; break }
    if ($out -notmatch 'Wrong password') { throw "서명을 시험하지 못했습니다:`n$out" }
    Write-Host "암호가 맞지 않습니다 ($attempt/3)."
}
$pw = $null
if ($null -eq $plain) { throw '서명 키 암호가 3번 틀렸습니다.' }

# 1. 빌드 (설치 파일 + release 실행 파일)
& "$PSScriptRoot\build.ps1"
$version = (Select-String -Path "$app\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$tag = "v$version"
$dist = Join-Path $app 'dist'
$setup = Join-Path $dist "ToyTerm_${version}_x64-setup.exe"
$portable = Join-Path $dist "ToyTerm_${version}_x64_portable.exe"
Copy-Item "$app\target\release\gpui-app.exe" $portable -Force

# 2. 서명 (암호는 맨 앞에서 확인해 둔 것을 쓴다)
$env:TOYTERM_SIGNING_KEY_PATH = $key
$env:TOYTERM_SIGNING_KEY_PASSWORD = $plain
Remove-Item "$setup.sig" -ErrorAction SilentlyContinue
try { & $signer sign $setup } finally { Remove-Item Env:TOYTERM_SIGNING_KEY_PASSWORD -ErrorAction SilentlyContinue; $plain = $null }
if (-not (Test-Path "$setup.sig")) { throw '서명 파일이 만들어지지 않았습니다 (암호가 틀렸을 수 있습니다)' }
# 올리기 전에 앱이 업데이트를 검증하는 것과 같은 조건(공개키, prehash만 허용)으로 한 번 더 확인한다.
& $signer verify $setup "$setup.sig" "$key.pub"
if ($LASTEXITCODE -ne 0) { throw '만든 서명이 공개키로 검증되지 않습니다. 올리지 않습니다.' }

# 3. latest.json (기존 앱과 같은 형식)
$latest = [ordered]@{
    version  = $version
    pub_date = (Get-Date).ToUniversalTime().ToString('o')
    platforms = [ordered]@{
        'windows-x86_64' = [ordered]@{
            signature = (Get-Content "$setup.sig" -Raw).Trim()
            url       = "https://github.com/hee0430/toy-terminal/releases/download/$tag/ToyTerm_${version}_x64-setup.exe"
        }
    }
}
$latestPath = Join-Path $dist 'latest.json'
[IO.File]::WriteAllText($latestPath, ($latest | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding $false))

# 4. 올리기
git -C $root fetch origin main --quiet
git -C $root merge-base --is-ancestor HEAD origin/main; $ok = ($LASTEXITCODE -eq 0)
if (-not $ok) { throw "현재 커밋이 origin/main에 없습니다. 먼저 main에 올려 주세요." }
if (-not $Yes) {
    $a = Read-Host "$tag 릴리즈를 GitHub에 올릴까요? (y/N)"
    if ($a -ne 'y') { Write-Host '중단했습니다. 파일은 gpui\dist 에 있습니다.'; return }
}
$files = @($setup, $portable, $latestPath)
gh release view $tag --repo hee0430/toy-terminal 2>$null | Out-Null
if ($LASTEXITCODE -eq 0) {
    gh release upload $tag @files --clobber --repo hee0430/toy-terminal
} else {
    $n = if ($Notes) { $Notes } else { "ToyTerm $version" }
    gh release create $tag @files --target main --title "ToyTerm $version" --notes $n --repo hee0430/toy-terminal
}
Write-Host "완료: $tag"
