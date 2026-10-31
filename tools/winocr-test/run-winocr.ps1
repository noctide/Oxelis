# Windows 系统 OCR（Windows.Media.Ocr）测试脚本
# 请在 "Windows PowerShell"（powershell.exe，Win10/11 自带）中运行，不要用 PowerShell 7（pwsh）。
# 用法：  powershell -ExecutionPolicy Bypass -File .\run-winocr.ps1
param(
    [string]$ImageDir = "$PSScriptRoot\images",
    [string]$OutDir   = "$PSScriptRoot\winocr_out",
    [string[]]$Langs  = @("en-US", "zh-Hans-CN")
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.Ocr.OcrEngine,              Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrResult,              Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder,   Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap,  Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Storage.StorageFile,              Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.IRandomAccessStream, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Globalization.Language,           Windows.Foundation, ContentType = WindowsRuntime]

$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
    $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, $type) {
    $t = $asTask.MakeGenericMethod($type).Invoke($null, @($op))
    $null = $t.Wait(-1)
    $t.Result
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$report = @()
foreach ($lang in $Langs) {
    $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage([Windows.Globalization.Language]::new($lang))
    if ($null -eq $engine) {
        Write-Warning "语言 $lang 没有安装 OCR 语言包，已跳过。（设置 > 时间和语言 > 语言和区域 > 添加语言）"
        continue
    }
    foreach ($img in Get-ChildItem -Path $ImageDir -Filter *.png) {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $file    = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($img.FullName)) ([Windows.Storage.StorageFile])
        $stream  = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
        $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        $bmp     = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
        $res     = Await ($engine.RecognizeAsync($bmp)) ([Windows.Media.Ocr.OcrResult])
        $sw.Stop()
        $lines = @()
        foreach ($l in $res.Lines) {
            $words = @()
            foreach ($w in $l.Words) {
                $r = $w.BoundingRect
                $words += [pscustomobject]@{ t = $w.Text; x = $r.X; y = $r.Y; w = $r.Width; h = $r.Height }
            }
            $lines += [pscustomobject]@{ words = $words }
        }
        $obj = [pscustomobject]@{ image = $img.Name; lang = $lang; width = $bmp.PixelWidth; height = $bmp.PixelHeight; ms = $sw.ElapsedMilliseconds; lines = $lines }
        $outFile = Join-Path $OutDir ("{0}.{1}.json" -f $img.BaseName, $lang)
        $obj | ConvertTo-Json -Depth 8 | Out-File -FilePath $outFile -Encoding utf8
        $report += "{0,-14} {1,-10} {2,6} ms  {3} lines" -f $img.BaseName, $lang, $sw.ElapsedMilliseconds, $res.Lines.Count
        $stream.Dispose()
    }
}
$report | Tee-Object -FilePath (Join-Path $OutDir "_summary.txt")
Write-Host "`n完成。请把整个 winocr_out 文件夹打包发回。"
