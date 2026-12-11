//! Rule-based detection: regex patterns with checksums and German letter
//! context words. Deterministic, fast and testable.
//!
//! This is the first detection layer from the README. A GLiNER model (via
//! ONNX) can be added later as a second layer; the user can also hide any
//! text by hand in the review gate.

use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Label {
    Person,
    Org,
    Address,
    Email,
    Phone,
    Iban,
    TaxId,
    CaseNo,
    DateOfBirth,
    Custom,
}

impl Label {
    pub fn as_str(self) -> &'static str {
        match self {
            Label::Person => "PERSON",
            Label::Org => "ORG",
            Label::Address => "ADDRESS",
            Label::Email => "EMAIL",
            Label::Phone => "PHONE",
            Label::Iban => "IBAN",
            Label::TaxId => "TAX_ID",
            Label::CaseNo => "CASE_NO",
            Label::DateOfBirth => "DATE_OF_BIRTH",
            Label::Custom => "CUSTOM",
        }
    }

    pub const ALL: [Label; 10] = [
        Label::Person,
        Label::Org,
        Label::Address,
        Label::Email,
        Label::Phone,
        Label::Iban,
        Label::TaxId,
        Label::CaseNo,
        Label::DateOfBirth,
        Label::Custom,
    ];

    pub fn parse(s: &str) -> Option<Label> {
        let s = s.to_ascii_uppercase().replace(' ', "_");
        Label::ALL.into_iter().find(|l| l.as_str() == s)
    }

    /// Values that are mostly digits: compare them with spaces, dashes and
    /// slashes stripped, because OCR and people format them differently.
    pub fn is_numeric(self) -> bool {
        matches!(
            self,
            Label::Iban | Label::Phone | Label::TaxId | Label::CaseNo | Label::DateOfBirth
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Regex,
    User,
    Question,
}

/// A detected sensitive span. Offsets are byte offsets into the text the
/// detector ran on. Shown to the user in the local UI only.
#[derive(Clone, Serialize)]
pub struct Entity {
    pub id: usize,
    pub text: String,
    pub label: Label,
    pub start: usize,
    pub end: usize,
    pub score: f32,
    pub source: Source,
    pub placeholder: String,
    pub uncertain: bool,
    pub hidden: bool,
}

/// A raw hit before merging and placeholder assignment.
#[derive(Clone)]
pub struct Hit {
    pub start: usize,
    pub end: usize,
    pub label: Label,
    pub score: f32,
    pub uncertain: bool,
}

const UP: &str = r"\p{Lu}";
const LO: &str = r"\p{Ll}";

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

static IBAN: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b[A-Z]{2}\d{2}(?:[ ]?[A-Z0-9]{4}){2,7}(?:[ ]?[A-Z0-9]{1,3})?\b"));
static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b"));
static PHONE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:\+49|0049|\b0)[1-9][\d \t/()-]{5,18}\d"));
static PHONE_CTX: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:tel\.?|telefon|mobil|handy|fax)\s*:?\s*(\+?[\d][\d \t/()-]{5,18}\d)"));
static TAX_ID_11: LazyLock<Regex> = LazyLock::new(|| re(r"\b\d{2} ?\d{3} ?\d{3} ?\d{3}\b"));
static TAX_ID_CTX: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:steuer-?id|steuerliche identifikationsnummer|identifikationsnummer|idnr\.?)\s*:?\s*$")
});
static STEUERNUMMER: LazyLock<Regex> = LazyLock::new(|| re(r"\b\d{2,3}/\d{3,4}/\d{4,5}\b"));
static CASE_NO: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:aktenzeichen|az\.|gesch[äa]ftszeichen|kassenzeichen|kundennummer|beitragsnummer|kunden-nr\.?|vertragsnummer|vertrags-nr\.?|mietvertragsnummer|mitgliedsnummer|versicherungsnummer|rentenversicherungsnummer|steuernummer|referenz(?:nummer)?|objekt-?nr\.?|wohnungs-?nr\.?|bg-nummer|nummer der bedarfsgemeinschaft)\s*:?\s*([A-Z0-9][A-Z0-9/.\- ]{2,28}[A-Z0-9])")
});
static DOB: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:geb\.|geboren am|geburtsdatum:?)\s*(\d{1,2}\.\s?\d{1,2}\.\s?\d{4})")
});
static STREET: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"\b(?:[{UP}][{LO}]+[- ])?[{UP}][{LO}]*(?:straße|strasse|str\.|weg|allee|platz|gasse|ring|damm|ufer|chaussee|steig|pfad)[ \t]+\d+[ \t]?[a-zA-Z]?\b|\b[{UP}][{LO}]+er[ \t]+(?:Straße|Strasse|Str\.|Weg|Allee|Platz|Ring|Damm)[ \t]+\d+[ \t]?[a-zA-Z]?\b|\b(?:[{UP}][{LO}]+-){{1,3}}(?:Straße|Strasse|Str\.|Weg|Allee|Platz|Ring|Damm|Ufer)[ \t]+\d+[ \t]?[a-zA-Z]?\b"
    ))
});
static POSTCODE_CITY: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(r"\b\d{{5}}[ \t]+[{UP}][{LO}]+(?:[- ][{UP}][{LO}]+)?"))
});
static FLOOR: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\b(?:\d\.\s?(?:OG|Obergeschoss|Etage)|(?:Vorderhaus|Hinterhaus|Seitenflügel)(?:,?\s*\d\.\s?OG)?|(?:WE|Wohnung)\s+(?:Nr\.\s*)?\d+[a-z]?)\b")
});
static PERSON_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"\b(?:Herrn?|Frau|Hr\.|Fr\.)[ \t]+(?:(?:Dr\.|Prof\.)[ \t]+)*((?:[{UP}]\.[ \t]?|[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?[ \t]+)?[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?)"
    ))
});
static PERSON_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:Mieter(?:in)?|Vermieter(?:in)?|Name|Vor- und Nachname|Absender(?:in)?|Empfänger(?:in)?|Antragsteller(?:in)?|Ansprechpartner(?:in)?|Sachbearbeiter(?:in)?|Kontoinhaber(?:in)?|Unterzeichner(?:in)?)\s*:[ \t]*([{UP}][{LO}]+(?:-[{UP}][{LO}]+)?(?:[ \t]+[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?){{1,2}})"
    ))
});
static NAME_LINE: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^[ \t]*((?:(?:Dr\.|Prof\.)[ \t]+)?[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?(?:[ \t]+[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?){{1,2}})[ \t]*$"
    ))
});
static ORG: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"\b[{UP}][\w&.\-]*(?:[ \t]+[{UP}&][\w&.\-]*){{0,4}}[ \t]+(?:GmbH(?:[ \t]*&[ \t]*Co\.[ \t]*KG)?|mbH|AG|KG|GbR|e\.[ \t]?V\.|UG)"
    ))
});

/// Words that look like names on their own line but are not people.
const NOT_NAMES: &[&str] = &[
    "Mit", "Sehr", "Betreff", "Ihre", "Ihr", "Unser", "Unsere", "Anlage", "Anlagen", "Seite",
    "Datum", "Bescheid", "Mieterhöhung", "Kündigung", "Rechtsbehelfsbelehrung", "Hinweis",
    "Hinweise", "Freundliche", "Freundlichen", "Grüße", "Grüßen", "Finanzamt", "Jobcenter",
    "Bürgeramt", "Landesamt", "Bezirksamt", "Ausländerbehörde", "Bundesagentur", "Deutsche",
    "Rundfunkbeitrag", "Beitragsservice", "Krankenkasse", "Hausverwaltung", "Berlin", "Hamburg",
    "München", "Köln", "Frankfurt", "Leipzig", "Dresden", "Bankverbindung", "Telefon", "Zahlung",
    "Begründung", "Nachzahlung", "Mahnung", "Widerspruch", "Frist", "Kaution", "Absender",
    "Empfänger", "Steuerbescheid", "Einkommensteuerbescheid", "Nebenkostenabrechnung", "Ort",
    "Postanschrift", "Öffnungszeiten", "Im", "Auftrag", "Ihr", "Team", "Kundenservice", "Sprechzeiten", "Gläubiger", "Vermieter", "Mieter",
];

/// Capitalised words that follow a name in German sentences but are not names.
const NOT_NAME_SECOND: &[&str] = &[
    "Wohnung", "Miete", "Mietvertrag", "Kaution", "Antrag", "Konto", "Schreiben", "Brief",
    "Bescheid", "Vermieter", "Mieter", "Ihre", "Ihr", "Ihnen", "Sie", "Bitte", "Die", "Der", "Das",
    "Den", "Dem", "Des", "Ein", "Eine", "Wir", "Ich", "Er", "Es", "Am", "Im", "Zum", "Zur", "Vom",
    "Mit", "Bei", "Nach", "Für", "Unter", "Auf", "Wegen", "Anschrift", "Adresse", "Telefonnummer",
    "Unterschrift", "Zustimmung", "Forderung", "Nachzahlung", "Rückzahlung", "Abrechnung",
    "Einspruch", "Widerspruch", "Termin", "Akte", "Familie", "Sohn", "Tochter", "Ehemann",
    "Ehefrau", "Mutter", "Vater", "Kinder", "Arbeitgeber", "Bank", "Zimmer", "Haus", "Anfrage",
];

fn push(hits: &mut Vec<Hit>, start: usize, end: usize, label: Label, score: f32, uncertain: bool) {
    if end > start {
        hits.push(Hit { start, end, label, score, uncertain });
    }
}

/// IBAN check: ISO 13616 mod-97.
pub fn iban_valid(raw: &str) -> bool {
    let s: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if s.len() < 15 || s.len() > 34 {
        return false;
    }
    let rearranged = format!("{}{}", &s[4..], &s[..4]);
    let mut rem: u32 = 0;
    for c in rearranged.chars() {
        let v = match c {
            '0'..='9' => c as u32 - '0' as u32,
            'A'..='Z' => c as u32 - 'A' as u32 + 10,
            _ => return false,
        };
        rem = if v >= 10 { (rem * 100 + v) % 97 } else { (rem * 10 + v) % 97 };
    }
    rem == 1
}

/// German tax ID (Steuer-ID) check digit: ISO 7064 MOD 11,10.
pub fn steuer_id_valid(raw: &str) -> bool {
    let d: Vec<u32> = raw.chars().filter_map(|c| c.to_digit(10)).collect();
    if d.len() != 11 || d[0] == 0 {
        return false;
    }
    let mut product = 10;
    for &digit in &d[..10] {
        let mut sum = (digit + product) % 10;
        if sum == 0 {
            sum = 10;
        }
        product = (sum * 2) % 11;
    }
    let mut check = 11 - product;
    if check == 10 {
        check = 0;
    }
    check == d[10]
}

fn trim_span(text: &str, start: usize, end: usize) -> (usize, usize) {
    let s = &text[start..end];
    let lead = s.len() - s.trim_start().len();
    let trail = s.len() - s.trim_end().len();
    (start + lead, end - trail)
}

/// Run all rule-based detectors and merge overlapping hits.
pub fn detect(text: &str) -> Vec<Hit> {
    let mut hits = Vec::new();

    for m in IBAN.find_iter(text) {
        let valid = iban_valid(m.as_str());
        // A failed checksum is often an OCR slip (O/0, l/1): keep it, flag it.
        let digits = m.as_str().chars().filter(|c| c.is_ascii_digit()).count();
        if valid || digits >= 12 {
            push(&mut hits, m.start(), m.end(), Label::Iban, if valid { 0.99 } else { 0.6 }, !valid);
        }
    }
    for m in EMAIL.find_iter(text) {
        push(&mut hits, m.start(), m.end(), Label::Email, 0.99, false);
    }
    for c in PHONE_CTX.captures_iter(text) {
        let g = c.get(1).unwrap();
        push(&mut hits, g.start(), g.end(), Label::Phone, 0.95, false);
    }
    for m in PHONE.find_iter(text) {
        let digits = m.as_str().chars().filter(|c| c.is_ascii_digit()).count();
        if (8..=15).contains(&digits) {
            let (s, e) = trim_span(text, m.start(), m.end());
            push(&mut hits, s, e, Label::Phone, 0.7, true);
        }
    }
    for m in TAX_ID_11.find_iter(text) {
        let before = &text[..m.start()];
        let ctx_start = before.char_indices().rev().nth(40).map(|(i, _)| i).unwrap_or(0);
        let has_ctx = TAX_ID_CTX.is_match(&before[ctx_start..]);
        if steuer_id_valid(m.as_str()) {
            push(&mut hits, m.start(), m.end(), Label::TaxId, 0.97, false);
        } else if has_ctx {
            push(&mut hits, m.start(), m.end(), Label::TaxId, 0.6, true);
        }
    }
    for m in STEUERNUMMER.find_iter(text) {
        push(&mut hits, m.start(), m.end(), Label::TaxId, 0.85, false);
    }
    for c in CASE_NO.captures_iter(text) {
        let g = c.get(1).unwrap();
        // Stop at the end of the line and at trailing punctuation.
        let raw = &text[g.start()..g.end()];
        let cut = raw.find(['\n', '\r']).unwrap_or(raw.len());
        let (s, e) = trim_span(text, g.start(), g.start() + cut);
        let e = s + text[s..e].trim_end_matches(['.', '-', '/']).len();
        if text[s..e].chars().any(|c| c.is_ascii_digit()) {
            push(&mut hits, s, e, Label::CaseNo, 0.9, false);
        }
    }
    for c in DOB.captures_iter(text) {
        let g = c.get(1).unwrap();
        push(&mut hits, g.start(), g.end(), Label::DateOfBirth, 0.95, false);
    }
    for m in STREET.find_iter(text) {
        push(&mut hits, m.start(), m.end(), Label::Address, 0.9, false);
    }
    for m in POSTCODE_CITY.find_iter(text) {
        push(&mut hits, m.start(), m.end(), Label::Address, 0.85, false);
    }
    for m in FLOOR.find_iter(text) {
        push(&mut hits, m.start(), m.end(), Label::Address, 0.75, true);
    }
    for m in ORG.find_iter(text) {
        let (s, e) = trim_span(text, m.start(), m.end());
        push(&mut hits, s, e, Label::Org, 0.8, false);
    }
    for c in PERSON_TITLE.captures_iter(text) {
        let g = c.get(1).unwrap();
        // "Frau Schmidts Wohnung": German nouns are capitalised, so a second
        // word from this list is not part of the name.
        let mut end = g.end();
        let words: Vec<&str> = g.as_str().split([' ', '\t']).filter(|w| !w.is_empty()).collect();
        if words.len() == 2 && NOT_NAME_SECOND.contains(&words[1]) {
            end = g.start() + words[0].len();
        }
        push(&mut hits, g.start(), end, Label::Person, 0.9, false);
    }
    for c in PERSON_FIELD.captures_iter(text) {
        let g = c.get(1).unwrap();
        push(&mut hits, g.start(), g.end(), Label::Person, 0.9, false);
    }
    for h in &mut hits {
        (h.start, h.end) = trim_span(text, h.start, h.end);
    }
    detect_name_lines(text, &hits.clone(), &mut hits);

    let merged = merge(hits);
    extend_first_names(text, merged)
}

/// "Olena Kovalenko" where only "Kovalenko" was found (after "Frau"):
/// a capitalised word right before a known surname is the first name.
fn extend_first_names(text: &str, mut hits: Vec<Hit>) -> Vec<Hit> {
    let surnames: Vec<String> = hits
        .iter()
        .filter(|h| h.label == Label::Person)
        .filter_map(|h| text[h.start..h.end].split_whitespace().last().map(String::from))
        .filter(|s| s.chars().count() >= 3)
        .collect();
    let mut extra = Vec::new();
    for surname in surnames {
        let pat = format!(r"\b([{UP}][{LO}]+(?:-[{UP}][{LO}]+)?)[ \t]+{}\b", regex::escape(&surname));
        let Ok(r) = Regex::new(&pat) else { continue };
        for c in r.captures_iter(text) {
            let first = c.get(1).unwrap();
            let word = first.as_str();
            if NOT_NAMES.contains(&word) || NOT_NAME_SECOND.contains(&word)
                || matches!(word, "Herr" | "Herrn" | "Frau" | "Sehr" | "Liebe" | "Lieber" | "Geehrte" | "Geehrter")
            {
                continue;
            }
            extra.push(Hit { start: first.start(), end: c.get(0).unwrap().end(), label: Label::Person, score: 0.75, uncertain: true });
        }
    }
    hits.extend(extra);
    merge(hits)
}

/// Names on their own line: directly above a street address (address block)
/// or right after the closing formula (signature). Marked uncertain.
fn detect_name_lines(text: &str, found: &[Hit], hits: &mut Vec<Hit>) {
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        lines.push((offset, line.trim_end_matches(['\n', '\r'])));
        offset += line.len();
    }
    let is_address_line = |start: usize, len: usize| {
        found.iter().any(|h| h.label == Label::Address && h.start >= start && h.start < start + len.max(1))
    };
    for (i, &(start, line)) in lines.iter().enumerate() {
        let Some(c) = NAME_LINE.captures(line) else { continue };
        let g = c.get(1).unwrap();
        let first = g.as_str().split_whitespace().next().unwrap_or("");
        if NOT_NAMES.contains(&first)
            || g.as_str().split_whitespace().any(|w| NOT_NAMES.contains(&w))
        {
            continue;
        }
        let next_is_address = lines
            .get(i + 1)
            .is_some_and(|&(s, l)| is_address_line(s, l.len()));
        let after_closing = lines[..i]
            .iter()
            .rev()
            .find(|(_, l)| !l.trim().is_empty())
            .is_some_and(|(_, l)| {
                let l = l.to_lowercase();
                l.contains("grüße") || l.contains("grüßen") || l.contains("gruß") || l.contains("i. a.") || l.contains("i.a.")
            });
        if next_is_address || after_closing {
            push(hits, start + g.start(), start + g.end(), Label::Person, 0.7, true);
        }
    }
}

fn priority(label: Label) -> u8 {
    match label {
        Label::Iban | Label::Email | Label::TaxId => 5,
        Label::DateOfBirth | Label::CaseNo => 4,
        Label::Person => 3,
        Label::Address | Label::Org => 2,
        Label::Phone => 1,
        Label::Custom => 6,
    }
}

/// Resolve overlaps: keep the higher-priority, then longer, hit.
fn merge(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.sort_by(|a, b| {
        priority(b.label)
            .cmp(&priority(a.label))
            .then((b.end - b.start).cmp(&(a.end - a.start)))
            .then(b.score.total_cmp(&a.score))
    });
    let mut kept: Vec<Hit> = Vec::new();
    for h in hits {
        if kept.iter().all(|k| h.end <= k.start || h.start >= k.end) {
            kept.push(h);
        } else if let Some(k) = kept.iter_mut().find(|k| k.start == h.start && k.end == h.end) {
            // Same span from two detectors: confident if either is.
            k.uncertain &= h.uncertain;
        }
    }
    kept.sort_by_key(|h| h.start);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(text: &str) -> Vec<(String, Label)> {
        detect(text).into_iter().map(|h| (text[h.start..h.end].to_string(), h.label)).collect()
    }

    #[test]
    fn iban_checksum() {
        assert!(iban_valid("DE89 3704 0044 0532 0130 00"));
        assert!(!iban_valid("DE89 3704 0044 0532 0130 01"));
    }

    #[test]
    fn steuer_id_checksum() {
        assert!(steuer_id_valid("86095742719"));
        assert!(!steuer_id_valid("86095742718"));
    }

    #[test]
    fn finds_core_items() {
        let t = "Sehr geehrte Frau Anna Schmidt,\nIhre IBAN DE89 3704 0044 0532 0130 00 und Steuer-ID 86 095 742 719.\nAktenzeichen: 12 K 345/26\nE-Mail: anna.schmidt@example.de, Tel. 030 1234567\nMusterstraße 12, 10115 Berlin, geb. 03.04.1999";
        let found = labels(t);
        let has = |s: &str, l: Label| found.iter().any(|(t, x)| t == s && *x == l);
        assert!(has("Anna Schmidt", Label::Person), "{:?}", found.iter().map(|f| &f.0).collect::<Vec<_>>());
        assert!(has("DE89 3704 0044 0532 0130 00", Label::Iban));
        assert!(has("86 095 742 719", Label::TaxId));
        assert!(has("12 K 345/26", Label::CaseNo));
        assert!(has("anna.schmidt@example.de", Label::Email));
        assert!(has("030 1234567", Label::Phone));
        assert!(has("Musterstraße 12", Label::Address));
        assert!(has("10115 Berlin", Label::Address));
        assert!(has("03.04.1999", Label::DateOfBirth));
    }

    #[test]
    fn address_block_and_signature() {
        let t = "Anna Schmidt\nMusterstraße 12\n10115 Berlin\n\nMit freundlichen Grüßen\n\nKlaus Becker\n";
        let found = labels(t);
        assert!(found.iter().any(|(s, l)| s == "Anna Schmidt" && *l == Label::Person));
        assert!(found.iter().any(|(s, l)| s == "Klaus Becker" && *l == Label::Person));
    }

    #[test]
    fn keeps_amounts_and_deadlines() {
        let t = "Bitte zahlen Sie 450,00 EUR bis zum 15.01.2027 gemäß § 558 BGB.";
        assert!(detect(t).is_empty());
    }
}
