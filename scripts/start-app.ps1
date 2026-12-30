param([string]$Name = 'zim-desktop')

$root = Split-Path -Parent $PSScriptRoot
$candidates = @(
    (Join-Path $root "target\release\$Name.exe"),
    (Join-Path $root "target\debug\$Name.exe")
)
$exe = $candidates | Where-Object { Test-Path $_ } | Sort-Object { (Get-Item $_).LastWriteTime } -Descending | Select-Object -First 1
if (-not $exe) {
    Write-Error "未找到 $Name.exe，请先执行 cargo build -p $Name"
    exit 1
}
Start-Process -FilePath $exe -WorkingDirectory $root
