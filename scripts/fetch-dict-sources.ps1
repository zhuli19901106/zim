# Fetch dictionary source files into _dict_tmp (used by scripts/build-dict.mjs).
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-dict-sources.ps1
param(
    [string]$OutDir = (Join-Path $PSScriptRoot '..\_dict_tmp')
)

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$ProgressPreference = 'SilentlyContinue'

$files = @{
    'pinyin.txt' = 'https://raw.githubusercontent.com/mozillazg/pinyin-data/master/pinyin.txt'
    'phrases.txt' = 'https://raw.githubusercontent.com/mozillazg/phrase-pinyin-data/master/pinyin.txt'
    'jieba_dict.txt' = 'https://raw.githubusercontent.com/fxsjy/jieba/master/jieba/dict.txt'
}
foreach ($name in $files.Keys) {
    $dest = Join-Path $OutDir $name
    if (-not (Test-Path $dest)) {
        Write-Host "downloading $name ..."
        Invoke-WebRequest -Uri $files[$name] -OutFile $dest
    }
}

$subtlexTsv = Join-Path $OutDir 'subtlex_wf.tsv'
if (-not (Test-Path $subtlexTsv)) {
    $zip = Join-Path $OutDir 'subtlexchwf.zip'
    $raw = Join-Path $OutDir 'SUBTLEX-CH-WF'
    if (-not (Test-Path $raw)) {
        if (-not (Test-Path $zip)) {
            Write-Host 'downloading SUBTLEX-CH word frequencies ...'
            Invoke-WebRequest -Uri 'https://www.ugent.be/pp/experimentele-psychologie/en/research/documents/subtlexch/subtlexchwf.zip' -OutFile $zip
        }
        Expand-Archive -Path $zip -DestinationPath $OutDir -Force
    }
    $encoding = [Text.Encoding]::GetEncoding('GB18030')
    $text = [IO.File]::ReadAllText($raw, $encoding)
    [IO.File]::WriteAllText($subtlexTsv, $text, [Text.UTF8Encoding]::new($false))
    Write-Host 'converted SUBTLEX-CH-WF -> subtlex_wf.tsv (UTF-8)'
}

Write-Host "dictionary sources ready in $OutDir"
