//! German-aware sentence splitting. Deterministic, no model needed.
//!
//! Short lines (address blocks, headers, "Betreff:" lines) become their own
//! units; wrapped paragraph lines are joined and split at sentence ends,
//! skipping abbreviations and ordinal dates ("1. März").

const ABBREVIATIONS: &[&str] = &[
    "z.", "b.", "nr.", "abs.", "str.", "ggf.", "bzw.", "dr.", "hr.", "fr.", "ca.", "usw.",
    "inkl.", "gem.", "d.", "h.", "u.", "a.", "az.", "tel.", "geb.", "s.", "vgl.", "bspw.", "evtl.",
    "zzgl.", "i.", "v.", "m.", "o.", "prof.", "etc.", "lt.", "max.", "min.", "mtl.", "jan.",
    "feb.", "aug.", "sept.", "okt.", "nov.", "dez.", "ff.", "st.", "zw.", "bzgl.", "e.", "kg.",
];

const SHORT_LINE: usize = 60;

pub fn split(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split("\n\n") {
        let lines: Vec<&str> = para.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            continue;
        }
        let mut buf = String::new();
        for line in lines {
            if line.chars().count() < SHORT_LINE && !line.ends_with(',') && buf.is_empty() {
                out.extend(split_sentences(line));
            } else {
                if !buf.is_empty() {
                    buf.push(' ');
                }
                buf.push_str(line);
                if line.chars().count() < SHORT_LINE && !line.ends_with(',') {
                    out.extend(split_sentences(&buf));
                    buf.clear();
                }
            }
        }
        if !buf.is_empty() {
            out.extend(split_sentences(&buf));
        }
    }
    out
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes: Vec<(usize, char)> = text.char_indices().collect();
    for (i, &(pos, c)) in bytes.iter().enumerate() {
        if !matches!(c, '.' | '!' | '?') {
            continue;
        }
        let Some(&(next_pos, next)) = bytes.get(i + 1) else { continue };
        if !next.is_whitespace() {
            continue;
        }
        let after = text[next_pos..].trim_start().chars().next();
        if !after.is_some_and(|a| a.is_uppercase() || a == '"' || a == '„' || a == '(' || a == '[') {
            continue;
        }
        if c == '.' {
            let word_start = text[..pos].rfind(char::is_whitespace).map(|p| p + 1).unwrap_or(0);
            let word = text[word_start..=pos].to_lowercase();
            let core = word.trim_start_matches(['(', '"', '„']);
            if ABBREVIATIONS.contains(&core) || core.trim_end_matches('.').chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            // Single capital letter initials: "A. Schmidt".
            if core.chars().count() == 2 {
                continue;
            }
        }
        let s = text[start..=pos].trim();
        if !s.is_empty() {
            out.push(s.to_string());
        }
        start = next_pos;
    }
    let rest = text[start..].trim();
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn splits_letter() {
        let t = "Anna Schmidt\nMusterstraße 12\n\nSehr geehrte Frau Schmidt, gemäß § 558 BGB erhöhen wir die Miete zum 1. März 2027 um 45,00 EUR. Bitte stimmen Sie bis zum 31.01.2027 zu. Weitere Infos z. B. auf Seite 2.";
        let s = split(t);
        assert_eq!(s[0], "Anna Schmidt");
        assert_eq!(s[1], "Musterstraße 12");
        assert!(s[2].ends_with("45,00 EUR."), "{s:?}");
        assert_eq!(s[3], "Bitte stimmen Sie bis zum 31.01.2027 zu.");
        assert_eq!(s.len(), 5);
    }
}
