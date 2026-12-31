# Build release binaries and package the Windows installer (Inno Setup).
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Find-Cargo {
    $cmd = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    foreach ($p in @('D:\rust\cargo\bin\cargo.exe', "$env:USERPROFILE\.cargo\bin\cargo.exe")) {
        if (Test-Path $p) { return $p }
    }
    throw '找不到 cargo.exe，请先安装 Rust 工具链并加入 PATH。'
}

function Find-Iscc {
    if ($env:ISCC_EXE -and (Test-Path $env:ISCC_EXE)) { return $env:ISCC_EXE }
    $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    foreach ($p in @(
        'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
        'C:\Program Files\Inno Setup 6\ISCC.exe',
        'D:\Program Files (x86)\Inno Setup 6\ISCC.exe',
        'D:\Program Files\Inno Setup 6\ISCC.exe'
    )) {
        if (Test-Path $p) { return $p }
    }
    throw '找不到 Inno Setup 6 (ISCC.exe)，请安装 Inno Setup 6 或设置 ISCC_EXE。'
}

$cargoToml = Get-Content (Join-Path $root 'Cargo.toml') -Raw -Encoding UTF8
$m = [regex]::Match($cargoToml, '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"')
if (-not $m.Success) { throw '无法从 Cargo.toml 读取 workspace.package.version' }
$version = $m.Groups[1].Value
Write-Host "==> Zim version: $version"

$cargo = Find-Cargo
$iscc = Find-Iscc

if (-not $SkipBuild) {
    Write-Host '==> cargo build --workspace --release --locked'
    & $cargo build --workspace --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'x64 release 构建失败' }

    Write-Host '==> cargo build -p zim-tsf --release --target i686-pc-windows-msvc --locked'
    & $cargo build -p zim-tsf --release --target i686-pc-windows-msvc --locked
    if ($LASTEXITCODE -ne 0) { throw 'x86 TSF release 构建失败' }
}

$release = Join-Path $root 'target\release'
$x86Release = Join-Path $root 'target\i686-pc-windows-msvc\release'

$modelFiles = @(
    (Join-Path $root 'assets\sensevoice\model.int8.onnx'),
    (Join-Path $root 'assets\sensevoice\tokens.txt')
)
foreach ($p in $modelFiles) {
    if (-not (Test-Path $p)) {
        Write-Error "缺少 SenseVoice 模型文件：$p`n请先运行 .\download-sensevoice.cmd（或 scripts\download-sensevoice.ps1）下载模型权重。"
        exit 1
    }
}

$required = @(
    (Join-Path $release 'zim-desktop.exe'),
    (Join-Path $release 'zim-voice.exe'),
    (Join-Path $release 'zim-ime.exe'),
    (Join-Path $release 'zim_tsf.dll'),
    (Join-Path $x86Release 'zim_tsf.dll'),
    (Join-Path $root 'assets\sensevoice\sherpa\sherpa-onnx-c-api.dll'),
    (Join-Path $root 'assets\sensevoice\sherpa\onnxruntime.dll')
)
foreach ($p in $required) {
    if (-not (Test-Path $p)) {
        Write-Error "缺少打包所需文件：$p（请先执行完整 release 构建）"
        exit 1
    }
}

$dist = Join-Path $root 'dist'
$stage = Join-Path $dist 'stage'
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
$tsfDir = Join-Path $stage 'tsf'
$setupDir = Join-Path $stage 'setup'
$modelDir = Join-Path $stage 'models\sensevoice'
New-Item -ItemType Directory -Force -Path $tsfDir, $setupDir, $modelDir | Out-Null

# TSF is an in-proc DLL loaded into every host application. Ship every build
# under a content-hash filename so setup never overwrites a DLL that running
# processes have mapped; existing apps keep the old file until they exit and
# new activations load the new file via the updated registry pointer.
$tsf64Source = Join-Path $release 'zim_tsf.dll'
$tsf32Source = Join-Path $x86Release 'zim_tsf.dll'
$tsf64Hash = (Get-FileHash $tsf64Source -Algorithm SHA256).Hash.Substring(0, 16).ToLowerInvariant()
$tsf32Hash = (Get-FileHash $tsf32Source -Algorithm SHA256).Hash.Substring(0, 16).ToLowerInvariant()
$tsf64Name = "zim_tsf_$tsf64Hash.dll"
$tsf32Name = "zim_tsf32_$tsf32Hash.dll"

Copy-Item (Join-Path $release 'zim-desktop.exe') (Join-Path $stage 'zim-desktop.exe') -Force
Copy-Item (Join-Path $release 'zim-voice.exe') (Join-Path $stage 'zim-voice.exe') -Force
Copy-Item (Join-Path $release 'zim-ime.exe') (Join-Path $stage 'zim-ime.exe') -Force
Copy-Item (Join-Path $root 'assets\sensevoice\sherpa\sherpa-onnx-c-api.dll') (Join-Path $stage 'sherpa-onnx-c-api.dll') -Force
Copy-Item (Join-Path $root 'assets\sensevoice\sherpa\onnxruntime.dll') (Join-Path $stage 'onnxruntime.dll') -Force
Copy-Item $tsf64Source (Join-Path $tsfDir $tsf64Name) -Force
Copy-Item $tsf32Source (Join-Path $tsfDir $tsf32Name) -Force
Copy-Item (Join-Path $root 'assets\sensevoice\model.int8.onnx') (Join-Path $modelDir 'model.int8.onnx') -Force
Copy-Item (Join-Path $root 'assets\sensevoice\tokens.txt') (Join-Path $modelDir 'tokens.txt') -Force
Copy-Item (Join-Path $root 'scripts\installer-register-tsf.ps1') (Join-Path $setupDir 'register-tsf.ps1') -Force
Copy-Item (Join-Path $root 'scripts\installer-unregister-tsf.ps1') (Join-Path $setupDir 'unregister-tsf.ps1') -Force

Write-Host '==> compiling installer with Inno Setup...'
Write-Host "    TSF x64: $tsf64Name"
Write-Host "    TSF x86: $tsf32Name"
$iss = Join-Path $root 'installer\zim.iss'
& $iscc "/DMyAppVersion=$version" "/DZimTsfName=$tsf64Name" "/DZimTsf32Name=$tsf32Name" "/DSourceDir=$stage" "/DOutputDir=$dist" $iss
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup 编译失败' }

$installer = Join-Path $dist "Zim-Setup-$version.exe"
if (-not (Test-Path $installer)) { throw "未生成安装包：$installer" }
$file = Get-Item $installer
$hash = (Get-FileHash $installer -Algorithm SHA256).Hash
Write-Host ''
Write-Host "==> 安装包已生成：$($file.FullName)"
Write-Host ("    大小：{0:N1} MB" -f ($file.Length / 1MB))
Write-Host "    SHA-256：$hash"
