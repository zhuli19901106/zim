# Install Zim TSF text service for the current user.
# Writes COM / TIP registration under HKLM (requires elevation) and installs the
# language profile for the current user via input.dll!InstallLayoutOrTip.
param(
    [string]$DllPath = ""
)

$ErrorActionPreference = 'Stop'
$clsid = '{B5C3E2D1-7A4F-4E6B-9D2C-1F8A3B6C9D0E}'
$profileGuid = '{C4D5E6F7-8A9B-4C1D-A2E3-F4B5C6D7E8F9}'
$lang = '0x00000804'
$entry = "0x0804:$clsid$profileGuid"
$keyboardCategory = '{34745C63-B2F0-4784-8B67-5E12C8701A31}'

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    $quotedScript = '"' + $PSCommandPath + '"'
    $argsList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $quotedScript)
    if ($DllPath) {
        $argsList += @('-DllPath', ('"' + $DllPath + '"'))
    }
    Write-Host '需要管理员权限注册系统输入法，即将弹出 UAC 确认窗口…'
    $process = Start-Process -FilePath 'powershell.exe' -Verb RunAs -ArgumentList $argsList -Wait -PassThru
    exit $process.ExitCode
}

$root = Split-Path -Parent $PSScriptRoot
if (-not $DllPath) {
    $candidates = @(
        (Join-Path $root 'target\release\zim_tsf.dll'),
        (Join-Path $root 'target\debug\zim_tsf.dll')
    )
    $DllPath = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $DllPath -or -not (Test-Path $DllPath)) {
    Write-Error '未找到 zim_tsf.dll，请先执行 cargo build -p zim-tsf'
    exit 1
}

# Stop running Zim helper processes so their executables can be replaced
# (the voice push-to-talk monitor stays resident in the background).
foreach ($procName in @('zim-voice', 'zim-desktop', 'zim-ime', 'whisper-server')) {
    Get-Process -Name $procName -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}
$zimDir = Join-Path $env:LOCALAPPDATA 'zim'
New-Item -ItemType Directory -Force -Path $zimDir | Out-Null

$destDir = Join-Path $env:LOCALAPPDATA 'zim\tsf'
New-Item -ItemType Directory -Force -Path $destDir | Out-Null
$sourceDll = (Resolve-Path $DllPath).Path
$hash = (Get-FileHash -Path $sourceDll -Algorithm SHA256).Hash.Substring(0, 12).ToLowerInvariant()
# Versioned file name: running apps keep the previous DLL loaded, so a fixed
# file name cannot be overwritten while Zim is the active input method.
$destDll = Join-Path $destDir "zim_tsf_$hash.dll"
if (-not (Test-Path $destDll) -or (Get-FileHash -Path $destDll -Algorithm SHA256).Hash.Substring(0, 12).ToLowerInvariant() -ne $hash) {
    Copy-Item $sourceDll $destDll -Force
}

# Optional 32-bit TSF DLL (for 32-bit applications on 64-bit Windows).
$dll32 = ''
$candidates32 = @(
    (Join-Path $root 'target\i686-pc-windows-msvc\release\zim_tsf.dll'),
    (Join-Path $root 'target\i686-pc-windows-msvc\debug\zim_tsf.dll')
)
$source32 = $candidates32 | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($source32) {
    $source32 = (Resolve-Path $source32).Path
    $hash32 = (Get-FileHash -Path $source32 -Algorithm SHA256).Hash.Substring(0, 12).ToLowerInvariant()
    $dest32 = Join-Path $destDir "zim_tsf32_$hash32.dll"
    if (-not (Test-Path $dest32) -or (Get-FileHash -Path $dest32 -Algorithm SHA256).Hash.Substring(0, 12).ToLowerInvariant() -ne $hash32) {
        Copy-Item $source32 $dest32 -Force
    }
    $dll32 = $dest32
} else {
    Write-Host '未找到 32 位 zim_tsf.dll（可选）；32 位应用将无法使用 TSF 版，但钩子宿主仍可用。'
}

# Copy the bundled settings/voice app so the status bar menu can open it.
$desktopCandidates = @(
    (Join-Path $root 'target\release\zim-desktop.exe'),
    (Join-Path $root 'target\debug\zim-desktop.exe')
)
$desktopSource = $desktopCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($desktopSource) {
    $desktopDest = Join-Path $env:LOCALAPPDATA 'zim\zim-desktop.exe'
    Copy-Item $desktopSource $desktopDest -Force
    Write-Host "已安装桌面端：$desktopDest"
}
$voiceCandidates = @(
    (Join-Path $root 'target\release\zim-voice.exe'),
    (Join-Path $root 'target\debug\zim-voice.exe')
)
$voiceSource = $voiceCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($voiceSource) {
    $voiceDest = Join-Path $env:LOCALAPPDATA 'zim\zim-voice.exe'
    Copy-Item $voiceSource $voiceDest -Force
    Write-Host "已安装语音输入助手：$voiceDest"
}

# Local SenseVoiceSmall model (sherpa-onnx, CPU) and runtime DLLs.
$senseSrc = Join-Path $root 'assets\sensevoice'
$senseRuntime = Join-Path $senseSrc 'sherpa'
if (Test-Path $senseRuntime) {
    Copy-Item (Join-Path $senseRuntime '*.dll') $zimDir -Force
    Write-Host "已安装本地语音识别运行库（SenseVoiceSmall / sherpa-onnx）"
} else {
    Write-Host '警告：未找到 assets\sensevoice\sherpa 运行库，本地语音识别可能无法启动。'
}
$senseModelDir = Join-Path $env:APPDATA 'zim\models\sensevoice'
$senseFiles = @('model.int8.onnx', 'tokens.txt')
$senseReady = $true
foreach ($name in $senseFiles) {
    $src = Join-Path $senseSrc $name
    $dst = Join-Path $senseModelDir $name
    if (-not (Test-Path $src)) {
        $senseReady = $false
        continue
    }
    $needsCopy = -not (Test-Path $dst)
    if (-not $needsCopy) {
        $needsCopy = (Get-Item $src).Length -ne (Get-Item $dst).Length
    }
    if ($needsCopy) {
        New-Item -ItemType Directory -Force -Path $senseModelDir | Out-Null
        Copy-Item $src $dst -Force
    }
}
if ($senseReady) {
    Write-Host "已准备本地 SenseVoice 模型：$senseModelDir"
} else {
    Write-Host '警告：assets\sensevoice 中缺少 model.int8.onnx 或 tokens.txt，请先运行 .\download-sensevoice.cmd 下载模型权重；本地语音识别暂不可用，远程 Qwen3-ASR API 仍可使用。'
}

function Set-RegDefault([string]$Path, [string]$Value) {
    if (-not (Test-Path $Path)) { New-Item -Path $Path -Force | Out-Null }
    Set-Item -Path $Path -Value $Value -Force
}

# COM in-proc server registration.
$comRoots = @('HKLM:\SOFTWARE\Classes\CLSID', 'HKCU:\Software\Classes\CLSID')
$tipRoots = @('HKLM:\SOFTWARE\Microsoft\CTF\TIP')
if ($dll32) {
    $comRoots += @('HKLM:\SOFTWARE\WOW6432Node\Classes\CLSID', 'HKCU:\Software\Classes\WOW6432Node\CLSID')
    $tipRoots += 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\CTF\TIP'
}
foreach ($comRoot in $comRoots) {
    $server = Join-Path $comRoot $clsid
    Set-RegDefault $server 'Zim 输入法'
    $inproc = Join-Path $server 'InprocServer32'
    $binary = if ($comRoot -like '*WOW6432Node*') { $dll32 } else { $destDll }
    Set-RegDefault $inproc $binary
    Set-ItemProperty -Path $inproc -Name 'ThreadingModel' -Value 'Apartment'
}

# TSF language profile and keyboard TIP category (x64 and optional x86).
foreach ($tipRoot in $tipRoots) {
    $binary = if ($tipRoot -like '*WOW6432Node*') { $dll32 } else { $destDll }
    $tip = "$tipRoot\$clsid"
    $profileKey = "$tip\LanguageProfile\$lang\$profileGuid"
    New-Item -Path $profileKey -Force | Out-Null
    Set-ItemProperty -Path $profileKey -Name 'Description' -Value 'Zim 输入法'
    Set-ItemProperty -Path $profileKey -Name 'IconFile' -Value $binary
    New-ItemProperty -Path $profileKey -Name 'IconIndex' -PropertyType DWord -Value 0 -Force | Out-Null
    New-ItemProperty -Path $profileKey -Name 'Enable' -PropertyType DWord -Value 1 -Force | Out-Null

    $category = "$tip\Category\Category\$keyboardCategory\$clsid"
    Set-RegDefault $category ''
    $item = "$tip\Category\Item\$clsid"
    Set-RegDefault $item 'Zim 输入法'
    $itemCategory = "$item\$keyboardCategory"
    Set-RegDefault $itemCategory ''
}

# Enable the profile for the current user (writes HKCU only).
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class ZimInputDll {
    [DllImport("input.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    public static extern bool InstallLayoutOrTip(string psz, uint flags);
}
'@
$installed = [ZimInputDll]::InstallLayoutOrTip($entry, 0)
if (-not $installed) {
    Write-Error "InstallLayoutOrTip 失败 (Win32=$([Runtime.InteropServices.Marshal]::GetLastWin32Error()))"
    exit 1
}

Write-Host 'Zim 输入法已注册。'
Write-Host "  x64 DLL: $destDll"
if ($dll32) { Write-Host "  x86 DLL: $dll32" }
Write-Host '  按 Win+Space 切换到「Zim 输入法」；或到 设置 → 时间和语言 → 语言和区域 → 中文 → 选项 中添加。'

# One-shot cleanup of toolbars leaked by older TSF DLL builds still resident
# in long-lived host processes (Explorer, WeChat, browsers, editors, ...).
$installedVoice = Join-Path $zimDir 'zim-voice.exe'
if (Test-Path $installedVoice) {
    Start-Process -FilePath $installedVoice -ArgumentList '--cleanup-status-bars' -WindowStyle Hidden -Wait
}

$restartTargets = @('notepad', 'notepad++', 'Code', 'chrome', 'msedge', 'firefox', 'WINWORD', 'EXCEL', 'POWERPNT', 'WindowsTerminal')
$openTargets = Get-Process -Name $restartTargets -ErrorAction SilentlyContinue | Sort-Object Name -Unique
if ($openTargets) {
    Write-Host ''
    Write-Host '注意：输入法 DLL 会随程序加载并常驻进程。以下已打开的程序仍在使用旧版本，请完全退出后重新打开，再切换输入法测试：'
    Write-Host ('  ' + (($openTargets | ForEach-Object { $_.Name }) -join '、'))
}
