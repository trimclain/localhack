# One-time setup on Windows: OCR engine, PDF renderer, German OCR data, local model.
# Run from the repository root:  powershell -ExecutionPolicy Bypass -File scripts\setup.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

Write-Host "1/4 Tesseract OCR"
if (-not (Test-Path "C:\Program Files\Tesseract-OCR\tesseract.exe")) {
    winget install --id UB-Mannheim.TesseractOCR -e --silent --accept-package-agreements --accept-source-agreements
}

Write-Host "2/4 PDFium (renders scanned PDF pages for OCR)"
$pdfium = Join-Path $root "vendor\pdfium"
if (-not (Test-Path "$pdfium\bin\pdfium.dll")) {
    New-Item -ItemType Directory -Force $pdfium | Out-Null
    $tgz = Join-Path $env:TEMP "pdfium-win-x64.tgz"
    Invoke-WebRequest "https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-win-x64.tgz" -OutFile $tgz
    tar -xzf $tgz -C $pdfium
}

Write-Host "3/4 German + English OCR data"
$tess = Join-Path $root "vendor\tessdata"
New-Item -ItemType Directory -Force $tess | Out-Null
foreach ($lang in "deu", "eng", "osd") {
    $f = Join-Path $tess "$lang.traineddata"
    if (-not (Test-Path $f)) {
        Invoke-WebRequest "https://github.com/tesseract-ocr/tessdata_best/raw/main/$lang.traineddata" -OutFile $f
    }
}

Write-Host "4/4 Local model in Lemonade (Lemonade must be running)"
$body = '{"model_name":"Qwen3-1.7B-GGUF"}'
try {
    Invoke-RestMethod -Method Post -Uri "http://localhost:13305/api/v1/pull" -ContentType "application/json" -Body $body | Out-Null
} catch {
    Write-Warning "Could not reach Lemonade on port 13305. Start it, then run: lemonade pull Qwen3-1.7B-GGUF"
}
Write-Host "Done. Run: cargo run -p privacy-avatar"
