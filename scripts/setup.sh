#!/usr/bin/env bash
# One-time setup on macOS / Linux: OCR engine, PDF renderer, German OCR data, local model.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"

echo "1/4 Tesseract OCR"
if ! command -v tesseract >/dev/null; then
  if command -v brew >/dev/null; then brew install tesseract; else sudo apt-get install -y tesseract-ocr; fi
fi

echo "2/4 PDFium"
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) pkg=pdfium-mac-arm64 ;;
  Darwin-*) pkg=pdfium-mac-x64 ;;
  Linux-aarch64) pkg=pdfium-linux-arm64 ;;
  *) pkg=pdfium-linux-x64 ;;
esac
mkdir -p "$root/vendor/pdfium"
[ -e "$root/vendor/pdfium/lib/libpdfium.so" ] || [ -e "$root/vendor/pdfium/lib/libpdfium.dylib" ] || \
  curl -sL "https://github.com/bblanchon/pdfium-binaries/releases/latest/download/$pkg.tgz" | tar -xz -C "$root/vendor/pdfium"
# pdfium-binaries put the library in lib/ on macOS/Linux; the app looks in bin/.
mkdir -p "$root/vendor/pdfium/bin" && cp -f "$root"/vendor/pdfium/lib/libpdfium.* "$root/vendor/pdfium/bin/" 2>/dev/null || true

echo "3/4 German + English OCR data"
mkdir -p "$root/vendor/tessdata"
for lang in deu eng osd; do
  f="$root/vendor/tessdata/$lang.traineddata"
  [ -e "$f" ] || curl -sL -o "$f" "https://github.com/tesseract-ocr/tessdata_best/raw/main/$lang.traineddata"
done

echo "4/4 Local model in Lemonade"
curl -s -X POST http://localhost:13305/api/v1/pull -H "Content-Type: application/json" -d '{"model_name":"Qwen3-1.7B-GGUF"}' >/dev/null \
  || echo "Start Lemonade, then run: lemonade pull Qwen3-1.7B-GGUF"
echo "Done. Run: cargo run -p privacy-avatar"
