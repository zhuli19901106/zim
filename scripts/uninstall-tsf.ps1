# Uninstall Zim TSF text service for the current user.
$ErrorActionPreference = 'Stop'
$clsid = '{B5C3E2D1-7A4F-4E6B-9D2C-1F8A3B6C9D0E}'
$profileGuid = '{C4D5E6F7-8A9B-4C1D-A2E3-F4B5C6D7E8F9}'
$entry = "0x0804:$clsid$profileGuid"

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    $quotedScript = '"' + $PSCommandPath + '"'
    Write-Host '需要管理员权限卸载系统输入法，即将弹出 UAC 确认窗口…'
    $process = Start-Process -FilePath 'powershell.exe' -Verb RunAs -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $quotedScript) -Wait -PassThru
    exit $process.ExitCode
}

Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class ZimInputDllUninstall {
    [DllImport("input.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    public static extern bool InstallLayoutOrTip(string psz, uint flags);
}
'@
[void][ZimInputDllUninstall]::InstallLayoutOrTip($entry, 1)

foreach ($procName in @('zim-voice', 'zim-desktop', 'zim-ime', 'whisper-server')) {
    Get-Process -Name $procName -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}

$paths = @(
    "HKLM:\SOFTWARE\Classes\CLSID\$clsid",
    "HKCU:\Software\Classes\CLSID\$clsid",
    "HKLM:\SOFTWARE\WOW6432Node\Classes\CLSID\$clsid",
    "HKCU:\Software\Classes\WOW6432Node\CLSID\$clsid",
    "HKLM:\SOFTWARE\Microsoft\CTF\TIP\$clsid",
    "HKLM:\SOFTWARE\WOW6432Node\Microsoft\CTF\TIP\$clsid",
    "HKCU:\Software\Microsoft\CTF\TIP\$clsid"
)
foreach ($path in $paths) {
    if (Test-Path $path) { Remove-Item -Path $path -Recurse -Force }
}

$destDir = Join-Path $env:LOCALAPPDATA 'zim\tsf'
if (Test-Path $destDir) {
    Remove-Item -Path $destDir -Recurse -Force -ErrorAction SilentlyContinue
}
$desktopExe = Join-Path $env:LOCALAPPDATA 'zim\zim-desktop.exe'
if (Test-Path $desktopExe) {
    Remove-Item -Path $desktopExe -Force -ErrorAction SilentlyContinue
}
$voiceExe = Join-Path $env:LOCALAPPDATA 'zim\zim-voice.exe'
if (Test-Path $voiceExe) {
    Remove-Item -Path $voiceExe -Force -ErrorAction SilentlyContinue
}
$zimDir = Join-Path $env:LOCALAPPDATA 'zim'
foreach ($dll in @('sherpa-onnx-c-api.dll', 'onnxruntime.dll')) {
    $path = Join-Path $zimDir $dll
    if (Test-Path $path) {
        Remove-Item -Path $path -Force -ErrorAction SilentlyContinue
    }
}
$senseDirs = @(
    (Join-Path $zimDir 'sensevoice'),
    (Join-Path $env:APPDATA 'zim\models\sensevoice'),
    (Join-Path $zimDir 'whisper')
)
foreach ($dir in $senseDirs) {
    if (Test-Path $dir) {
        Remove-Item -Path $dir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
$legacyWhisperModel = Join-Path $env:APPDATA 'zim\models\ggml-base.bin'
if (Test-Path $legacyWhisperModel) {
    Remove-Item -Path $legacyWhisperModel -Force -ErrorAction SilentlyContinue
}
Write-Host 'Zim 输入法已卸载。'
