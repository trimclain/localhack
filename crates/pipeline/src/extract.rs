//! Text extraction, all on this machine:
//! - `.txt`: read directly
//! - PDF: text layer via PDFium; pages without text (phone scans) are
//!   rendered to images and OCR'd with Tesseract
//! - photos/scans (`.jpg`, `.png`, `.tif`, `.webp`, `.bmp`): EXIF rotation
//!   fixed, cleaned up, OCR'd with Tesseract (German + English)
//!
//! Tesseract runs as a local subprocess; temporary page images are deleted
//! right after. Nothing here touches the network.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

#[derive(Debug)]
pub enum ExtractError {
    Pdf(String),
    Image(String),
    Ocr(String),
    NoText,
    Unsupported,
}

impl std::fmt::Display for ExtractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExtractError::Pdf(e) => write!(f, "could not read the PDF: {e}"),
            ExtractError::Image(e) => write!(f, "could not read the image: {e}"),
            ExtractError::Ocr(e) => write!(f, "text recognition (OCR) failed: {e}"),
            ExtractError::NoText => write!(f, "no readable text found in the document"),
            ExtractError::Unsupported => {
                write!(f, "unsupported file type: use PDF, JPG, PNG, TIFF, WEBP, BMP or TXT")
            }
        }
    }
}

impl std::error::Error for ExtractError {}

/// What was read and how. Shown in the "behind the scenes" panel.
#[derive(Clone, Serialize)]
pub struct Extracted {
    pub text: String,
    /// "text", "pdf_text", "ocr" or "pdf_text+ocr"
    pub method: String,
    pub pages: usize,
    pub ocr_pages: usize,
    /// Mean Tesseract word confidence (0-100) over OCR'd pages.
    pub ocr_confidence: Option<f32>,
    pub seconds: f32,
}

const IMAGE_EXT: &[&str] = &[".jpg", ".jpeg", ".png", ".tif", ".tiff", ".webp", ".bmp"];
/// A PDF page with fewer characters than this in its text layer is OCR'd.
const MIN_PAGE_TEXT: usize = 40;

/// Extract text from file bytes, choosing the method by name and content.
/// The file name itself is never sent anywhere.
pub fn extract(file_name: &str, bytes: &[u8]) -> Result<Extracted, ExtractError> {
    let started = std::time::Instant::now();
    let lower = file_name.to_lowercase();
    let mut out = if lower.ends_with(".pdf") || bytes.starts_with(b"%PDF") {
        extract_pdf(bytes)?
    } else if IMAGE_EXT.iter().any(|e| lower.ends_with(e)) || image::guess_format(bytes).is_ok() {
        let (text, conf) = ocr_image_bytes(bytes)?;
        Extracted { text, method: "ocr".into(), pages: 1, ocr_pages: 1, ocr_confidence: conf, seconds: 0.0 }
    } else if lower.ends_with(".txt") || lower.ends_with(".md") || !lower.contains('.') {
        Extracted {
            text: String::from_utf8_lossy(bytes).into_owned(),
            method: "text".into(),
            pages: 1,
            ocr_pages: 0,
            ocr_confidence: None,
            seconds: 0.0,
        }
    } else {
        return Err(ExtractError::Unsupported);
    };
    out.text = normalise(&out.text);
    if out.text.trim().is_empty() {
        return Err(ExtractError::NoText);
    }
    out.seconds = started.elapsed().as_secs_f32();
    Ok(out)
}

// ---------------------------------------------------------------- PDF ----

fn pdfium() -> Result<&'static pdfium_render::prelude::Pdfium, ExtractError> {
    use pdfium_render::prelude::*;
    static PDFIUM: OnceLock<Result<Pdfium, String>> = OnceLock::new();
    PDFIUM
        .get_or_init(|| {
            let mut dirs: Vec<PathBuf> = Vec::new();
            if let Ok(d) = std::env::var("PDFIUM_DIR") {
                dirs.push(d.into());
            }
            if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
                dirs.push(exe_dir.clone());
                dirs.push(exe_dir.join("vendor/pdfium/bin"));
            }
            for base in vendor_roots() {
                dirs.push(base.join("pdfium/bin"));
            }
            for d in dirs {
                let lib = Pdfium::pdfium_platform_library_name_at_path(&d);
                if lib.exists() {
                    if let Ok(b) = Pdfium::bind_to_library(&lib) {
                        return Ok(Pdfium::new(b));
                    }
                }
            }
            Pdfium::bind_to_system_library()
                .map(Pdfium::new)
                .map_err(|_| "PDFium library not found: run scripts/setup.ps1 (or setup.sh)".to_string())
        })
        .as_ref()
        .map_err(|e| ExtractError::Pdf(e.clone()))
}

/// Folders that may hold `vendor/` (PDFium, tessdata): next to the working
/// directory, and the repository root for development builds.
fn vendor_roots() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("vendor"), PathBuf::from("../vendor")];
    v.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor"));
    v
}

fn extract_pdf(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    use pdfium_render::prelude::*;
    let pdfium = match pdfium() {
        Ok(p) => p,
        // No PDFium: text-layer PDFs still work through the pure-Rust parser.
        Err(e) => return extract_pdf_fallback(bytes, e),
    };
    let doc = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|e| ExtractError::Pdf(e.to_string()))?;
    let mut texts = Vec::new();
    let (mut ocr_pages, mut conf_sum, mut conf_n) = (0, 0.0f32, 0);
    let pages = doc.pages();
    let n = pages.len() as usize;
    for page in pages.iter() {
        let layer = page.text().map(|t| t.all()).unwrap_or_default();
        if layer.trim().chars().count() >= MIN_PAGE_TEXT {
            texts.push(layer);
            continue;
        }
        // Scanned page: render at ~300 dpi for A4 and OCR it.
        let cfg = PdfRenderConfig::new().set_target_width(2480).set_maximum_height(3600);
        let bitmap = page.render_with_config(&cfg).map_err(|e| ExtractError::Pdf(e.to_string()))?;
        let img = bitmap.as_image().map_err(|e| ExtractError::Pdf(e.to_string()))?;
        let gray = image::DynamicImage::ImageLuma8(img.to_luma8());
        let (text, conf) = ocr_image(&gray)?;
        ocr_pages += 1;
        if let Some(c) = conf {
            conf_sum += c;
            conf_n += 1;
        }
        texts.push(text);
    }
    let method = match (ocr_pages, n) {
        (0, _) => "pdf_text",
        (o, n) if o == n => "ocr",
        _ => "pdf_text+ocr",
    };
    Ok(Extracted {
        text: texts.join("\n\n"),
        method: method.into(),
        pages: n,
        ocr_pages,
        ocr_confidence: (conf_n > 0).then(|| conf_sum / conf_n as f32),
        seconds: 0.0,
    })
}

fn extract_pdf_fallback(bytes: &[u8], why: ExtractError) -> Result<Extracted, ExtractError> {
    let result = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(bytes));
    match result {
        Ok(Ok(t)) if t.trim().chars().count() >= MIN_PAGE_TEXT => Ok(Extracted {
            text: t,
            method: "pdf_text".into(),
            pages: 1,
            ocr_pages: 0,
            ocr_confidence: None,
            seconds: 0.0,
        }),
        // Scanned PDF and no PDFium to render it: say what is missing.
        _ => Err(why),
    }
}

// ---------------------------------------------------------------- OCR ----

fn ocr_image_bytes(bytes: &[u8]) -> Result<(String, Option<f32>), ExtractError> {
    use image::ImageDecoder;
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| ExtractError::Image(e.to_string()))?;
    let mut decoder = reader.into_decoder().map_err(|e| ExtractError::Image(e.to_string()))?;
    // Phone photos are often stored sideways with an EXIF rotation flag,
    // which Tesseract ignores: apply it first.
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(|e| ExtractError::Image(e.to_string()))?;
    img.apply_orientation(orientation);
    ocr_image(&img)
}

/// Clean up a photo/scan and run Tesseract on it.
fn ocr_image(img: &image::DynamicImage) -> Result<(String, Option<f32>), ExtractError> {
    let mut gray = image::DynamicImage::ImageLuma8(img.to_luma8());
    // Tesseract works best with text ~30 px high: upscale small images,
    // downscale huge phone photos (faster, same accuracy).
    let w = gray.width();
    if w < 1600 {
        let f = 2000.0 / w as f32;
        gray = gray.resize((w as f32 * f) as u32, (gray.height() as f32 * f) as u32, image::imageops::FilterType::Lanczos3);
    } else if w > 3600 {
        gray = gray.resize(3000, u32::MAX, image::imageops::FilterType::Triangle);
    }
    let dir = temp_dir()?;
    let path = dir.join("page.png");
    let res = (|| {
        gray.save(&path).map_err(|e| ExtractError::Image(e.to_string()))?;
        let (text, conf) = run_tesseract(&path, "3")?;
        // Low confidence: maybe rotated or unusual layout. Retry with
        // automatic orientation detection and keep the better result.
        if conf.is_some_and(|c| c < 60.0) {
            if let Ok((t2, c2)) = run_tesseract(&path, "1") {
                if c2.unwrap_or(0.0) > conf.unwrap_or(0.0) {
                    return Ok((t2, c2));
                }
            }
        }
        Ok((text, conf))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    res
}

fn temp_dir() -> Result<PathBuf, ExtractError> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("privacy-avatar-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| ExtractError::Ocr(e.to_string()))?;
    Ok(dir)
}

pub fn tesseract_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("TESSERACT_PATH") {
        return Some(p.into());
    }
    let candidates: &[&str] = if cfg!(windows) {
        &[r"C:\Program Files\Tesseract-OCR\tesseract.exe", r"C:\Program Files (x86)\Tesseract-OCR\tesseract.exe"]
    } else {
        &["/opt/homebrew/bin/tesseract", "/usr/local/bin/tesseract", "/usr/bin/tesseract"]
    };
    for c in candidates {
        if Path::new(c).exists() {
            return Some(c.into());
        }
    }
    // Fall back to PATH.
    Command::new("tesseract").arg("--version").output().ok().filter(|o| o.status.success()).map(|_| "tesseract".into())
}

fn tessdata_dir() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("TESSDATA_DIR") {
        return Some(d.into());
    }
    vendor_roots().into_iter().map(|r| r.join("tessdata")).find(|d| d.join("deu.traineddata").exists())
}

fn run_tesseract(image: &Path, psm: &str) -> Result<(String, Option<f32>), ExtractError> {
    let exe = tesseract_path().ok_or_else(|| {
        ExtractError::Ocr("Tesseract is not installed (Windows: winget install UB-Mannheim.TesseractOCR)".into())
    })?;
    let mut cmd = Command::new(exe);
    cmd.arg(image).arg("stdout").args(["--psm", psm]);
    let tessdata = tessdata_dir();
    let langs = match &tessdata {
        Some(d) => {
            cmd.arg("--tessdata-dir").arg(d);
            if d.join("eng.traineddata").exists() { "deu+eng" } else { "deu" }
        }
        None => "deu+eng",
    };
    // Set TSV output directly: the "tsv" config file may not exist in our tessdata.
    cmd.args(["-l", langs, "-c", "tessedit_create_tsv=1", "-c", "tessedit_create_txt=0"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flash
    }
    let out = cmd.output().map_err(|e| ExtractError::Ocr(e.to_string()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // German data missing: retry with whatever is installed.
        if err.contains("deu") && tessdata.is_none() {
            return Err(ExtractError::Ocr("German OCR data (deu.traineddata) not found: run scripts/setup.ps1".into()));
        }
        return Err(ExtractError::Ocr(err.lines().next().unwrap_or("unknown error").to_string()));
    }
    Ok(tsv_to_text(&String::from_utf8_lossy(&out.stdout)))
}

/// Rebuild text from Tesseract TSV (keeps lines and paragraphs) and compute
/// the mean word confidence.
fn tsv_to_text(tsv: &str) -> (String, Option<f32>) {
    let mut out = String::new();
    let mut last_line: Option<(String, String, String)> = None;
    let mut last_par: Option<(String, String)> = None;
    let (mut sum, mut n) = (0.0f32, 0usize);
    for row in tsv.lines().skip(1) {
        let cols: Vec<&str> = row.split('\t').collect();
        if cols.len() < 12 || cols[0] != "5" {
            continue;
        }
        let word = cols[11].trim();
        if word.is_empty() {
            continue;
        }
        if let Ok(c) = cols[10].parse::<f32>() {
            if c >= 0.0 {
                sum += c;
                n += 1;
            }
        }
        let par = (cols[2].to_string(), cols[3].to_string());
        let line = (cols[2].to_string(), cols[3].to_string(), cols[4].to_string());
        if last_line.as_ref() != Some(&line) {
            if last_line.is_some() {
                out.push('\n');
                if last_par.as_ref() != Some(&par) {
                    out.push('\n');
                }
            }
            last_line = Some(line);
            last_par = Some(par);
        } else {
            out.push(' ');
        }
        out.push_str(word);
    }
    (out, (n > 0).then(|| sum / n as f32))
}

/// Normalise line endings and join words hyphenated across line breaks
/// ("Schmid-\nt" -> "Schmidt") so detection sees whole words.
pub fn normalise(text: &str) -> String {
    let t = text.replace("\r\n", "\n").replace('\r', "\n").replace('\u{00a0}', " ").replace('\u{000c}', "\n");
    let mut out = String::with_capacity(t.len());
    let chars: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '-'
            && i > 0
            && chars[i - 1].is_lowercase()
            && chars.get(i + 1) == Some(&'\n')
            && chars.get(i + 2).is_some_and(|c| c.is_lowercase())
        {
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn joins_hyphenation() {
        assert_eq!(super::normalise("Frau Schmid-\nt kommt"), "Frau Schmidt kommt");
        assert_eq!(super::normalise("Berlin-\nMitte"), "Berlin-\nMitte");
    }

    #[test]
    fn tsv_rebuilds_lines_and_paragraphs() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
5\t1\t1\t1\t1\t1\t0\t0\t0\t0\t90\tHerrn\n\
5\t1\t1\t1\t2\t1\t0\t0\t0\t0\t80\tArjun\n\
5\t1\t1\t1\t2\t2\t0\t0\t0\t0\t70\tMehta\n\
5\t1\t2\t1\t1\t1\t0\t0\t0\t0\t60\tHallo\n";
        let (t, c) = super::tsv_to_text(tsv);
        assert_eq!(t, "Herrn\nArjun Mehta\n\nHallo");
        assert_eq!(c, Some(75.0));
    }
}
