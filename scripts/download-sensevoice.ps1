# Download the SenseVoiceSmall INT8 model files into assets\sensevoice.
# Model weights are not tracked in git; run this once after cloning, before
# packaging the installer or deploying local speech recognition.
param(
    [string]$Destination,
    [string]$BaseUrl = 'https://modelscope.cn/models/poloniumrock/SenseVoiceSmallOnnx/resolve/master',
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $Destination) {
    $Destination = Join-Path $root 'assets\sensevoice'
} elseif (-not [System.IO.Path]::IsPathRooted($Destination)) {
    $Destination = Join-Path $root $Destination
}

if (-not $BaseUrl) {
    $BaseUrl = $env:ZIM_SENSEVOICE_BASE_URL
}
if (-not $BaseUrl) {
    $BaseUrl = 'https://modelscope.cn/models/poloniumrock/SenseVoiceSmallOnnx/resolve/master'
}
$base = $BaseUrl.TrimEnd('/')

$files = @(
    [pscustomobject]@{
        Name   = 'model.int8.onnx'
        Size   = 239233841
        Sha256 = 'c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51'
    },
    [pscustomobject]@{
        Name   = 'tokens.txt'
        Size   = 315894
        Sha256 = 'f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc'
    }
)

function Get-Sha256([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

New-Item -ItemType Directory -Force -Path $Destination | Out-Null
$curl = Get-Command curl.exe -ErrorAction SilentlyContinue

foreach ($file in $files) {
    $target = Join-Path $Destination $file.Name
    if ((Test-Path -LiteralPath $target) -and -not $Force) {
        $existing = Get-Item -LiteralPath $target
        if ($existing.Length -eq $file.Size -and (Get-Sha256 $target) -eq $file.Sha256) {
            Write-Host "已存在且校验通过：$target"
            continue
        }
        Write-Host "现有文件校验不匹配，重新下载：$($file.Name)"
    }

    $url = "$base/$($file.Name)"
    $part = "$target.part"
    if (Test-Path -LiteralPath $part) {
        Remove-Item -LiteralPath $part -Force
    }

    Write-Host "下载 $($file.Name) ..."
    if ($curl) {
        & $curl.Source -fL --retry 3 --retry-delay 2 --connect-timeout 30 --progress-bar -o $part $url
        if ($LASTEXITCODE -ne 0) {
            if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part -Force }
            throw "下载失败：$url"
        }
    } else {
        Invoke-WebRequest -Uri $url -OutFile $part -UseBasicParsing
    }

    if (-not (Test-Path -LiteralPath $part)) {
        throw "下载未生成文件：$part"
    }
    $actualSize = (Get-Item -LiteralPath $part).Length
    if ($actualSize -ne $file.Size) {
        Remove-Item -LiteralPath $part -Force
        throw "文件大小不匹配：$($file.Name) 期望 $($file.Size)，实际 $actualSize"
    }
    $actualHash = Get-Sha256 $part
    if ($actualHash -ne $file.Sha256) {
        Remove-Item -LiteralPath $part -Force
        throw "SHA-256 校验失败：$($file.Name) 期望 $($file.Sha256)，实际 $actualHash"
    }

    Move-Item -LiteralPath $part -Destination $target -Force
    Write-Host "完成：$target"
}

Write-Host ''
Write-Host 'SenseVoice 模型文件已就绪。'
Write-Host '接下来可执行 .\build-installer.cmd 生成安装包，或运行 .\install-tsf.cmd 部署本地语音。'
