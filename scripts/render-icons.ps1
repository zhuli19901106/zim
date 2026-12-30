# Rasterize Zim SVG icons into PNG sizes and Windows .ico files.
# Requires Chrome or Edge (headless SVG rendering) and System.Drawing.
param(
    [string]$IconsDir = (Join-Path $PSScriptRoot '..\assets\icons')
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$browser = @(
    'C:\Program Files\Google\Chrome\Application\chrome.exe',
    'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe'
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $browser) { throw 'Chrome or Edge is required to render SVG icons.' }

$themes = @{
    'green'  = 'zim-app-icon.svg'
    'red'    = 'zim-app-icon-red.svg'
    'silver' = 'zim-app-icon-silver.svg'
    'black'  = 'zim-app-icon-black.svg'
}
$sizes = @(16, 24, 32, 48, 64, 128, 256)

function ConvertTo-PngFrames([string]$srcPng, [int[]]$frameSizes, [string]$prefix) {
    $src = [System.Drawing.Image]::FromFile($srcPng)
    $results = @()
    try {
        foreach ($s in $frameSizes) {
            $bmp = New-Object System.Drawing.Bitmap($s, $s, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
            $g = [System.Drawing.Graphics]::FromImage($bmp)
            $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
            $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
            $g.Clear([System.Drawing.Color]::Transparent)
            $g.DrawImage($src, 0, 0, $s, $s)
            $g.Dispose()
            $path = Join-Path $IconsDir "$prefix-$s.png"
            $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
            $bmp.Dispose()
            $results += $path
        }
    } finally {
        $src.Dispose()
    }
    return $results
}

function Write-Ico([string[]]$pngPaths, [string]$outPath) {
    $frames = @()
    foreach ($p in $pngPaths) {
        $frames += ,([System.IO.File]::ReadAllBytes($p))
    }
    $count = $frames.Count
    $ms = New-Object System.IO.MemoryStream
    $bw = New-Object System.IO.BinaryWriter($ms)
    $bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$count)
    $offset = 6 + 16 * $count
    for ($i = 0; $i -lt $count; $i++) {
        $len = $frames[$i].Length
        if ($pngPaths[$i] -match '-(\d+)\.png$') { $dim = [int]$Matches[1] } else { throw "unexpected frame name: $($pngPaths[$i])" }
        $byteDim = if ($dim -ge 256) { [byte]0 } else { [byte]$dim }
        $bw.Write($byteDim)
        $bw.Write($byteDim)
        $bw.Write([byte]0); $bw.Write([byte]0)
        $bw.Write([uint16]1); $bw.Write([uint16]32)
        $bw.Write([uint32]$len); $bw.Write([uint32]$offset)
        $offset += $len
    }
    foreach ($f in $frames) { $bw.Write($f) }
    $bw.Flush()
    [System.IO.File]::WriteAllBytes($outPath, $ms.ToArray())
    $bw.Dispose(); $ms.Dispose()
}

foreach ($theme in $themes.Keys) {
    $svg = Join-Path $IconsDir $themes[$theme]
    $big = Join-Path $IconsDir "zim-app-icon-$theme-512.png"
    $svgUrl = 'file:///' + ($svg -replace '\\', '/')
    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    & $browser --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=1 `
        --default-background-color=00000000 --window-size=512,512 "--screenshot=$big" $svgUrl 2>&1 | Out-Null
    $ErrorActionPreference = $previousPreference
    if (-not (Test-Path $big)) { throw "failed to render $svg" }
    $frames = ConvertTo-PngFrames $big $sizes "zim-app-icon-$theme"
    $icoFrames = $frames | Where-Object { $_ -match '-(16|24|32|48|64|128|256)\.png$' }
    $icoName = if ($theme -eq 'green') { 'zim.ico' } else { "zim-$theme.ico" }
    Write-Ico $frames (Join-Path $IconsDir $icoName)
}

# Default 512 preview and 256 app icon.
Copy-Item (Join-Path $IconsDir 'zim-app-icon-green-512.png') (Join-Path $IconsDir 'zim-app-icon-512.png') -Force
Copy-Item (Join-Path $IconsDir 'zim-app-icon-green-256.png') (Join-Path $IconsDir 'zim-app-icon-256.png') -Force
Write-Host 'icons rendered'
