//! Text extraction. Plain text and text-layer PDFs only in this prototype;
//! OCR for photos/scans (Tesseract) is the next layer to add.

#[derive(Debug)]
pub enum ExtractError {
    Pdf(String),
    NoText,
    Unsupported,
}

impl std::fmt::Display for ExtractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExtractError::Pdf(e) => write!(f, "could not read PDF: {e}"),
            ExtractError::NoText => write!(f, "no text layer found (scanned PDF? OCR is not in this prototype yet)"),
            ExtractError::Unsupported => write!(f, "unsupported file type: use .txt or .pdf"),
        }
    }
}

impl std::error::Error for ExtractError {}

/// Extract text from file bytes, choosing the method by file name.
/// The file name itself is never sent anywhere.
pub fn extract(file_name: &str, bytes: &[u8]) -> Result<String, ExtractError> {
    let lower = file_name.to_lowercase();
    if lower.ends_with(".pdf") || bytes.starts_with(b"%PDF") {
        // pdf-extract can panic on malformed files: contain it (fail closed).
        let result = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(bytes));
        let text = match result {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => return Err(ExtractError::Pdf(e.to_string())),
            Err(_) => return Err(ExtractError::Pdf("parser crashed".into())),
        };
        let text = normalise(&text);
        if text.trim().is_empty() {
            return Err(ExtractError::NoText);
        }
        Ok(text)
    } else if lower.ends_with(".txt") || lower.ends_with(".md") || !lower.contains('.') {
        Ok(normalise(&String::from_utf8_lossy(bytes)))
    } else {
        Err(ExtractError::Unsupported)
    }
}

/// Normalise line endings and join words hyphenated across line breaks
/// ("Schmid-\nt" -> "Schmidt") so detection sees whole words.
pub fn normalise(text: &str) -> String {
    let t = text.replace("\r\n", "\n").replace('\r', "\n").replace('\u{00a0}', " ");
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
}
