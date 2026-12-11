//! Rule-based detection, layer 1 of 2 (layer 2 is the local LLM pass in
//! the `local` crate). Deterministic, fast, testable, and tolerant of
//! common OCR slips (missing colons, "a" for "ä", "O" for "0").
//!
//! Three kinds of rules:
//! 1. Labelled fields: a context word ("Reisepass-Nr.", "Geburtsort",
//!    "Steuer-ID", "Name") followed by a value. The value is read token by
//!    token and stops at the first ordinary word.
//! 2. Shapes: IBAN (mod-97), Steuer-ID (check digit), social security
//!    numbers, passport MRZ lines, e-mail, phone, streets, postcodes.
//! 3. Letter layout: names after "Frau"/"Herrn"/"Mr", address blocks,
//!    signatures, first names in front of a known surname.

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
    Passport,
    IdNumber,
    CaseNo,
    DateOfBirth,
    BirthPlace,
    Nationality,
    Custom,
}

impl Label {
    pub const ALL: [Label; 14] = [
        Label::Person,
        Label::Org,
        Label::Address,
        Label::Email,
        Label::Phone,
        Label::Iban,
        Label::TaxId,
        Label::Passport,
        Label::IdNumber,
        Label::CaseNo,
        Label::DateOfBirth,
        Label::BirthPlace,
        Label::Nationality,
        Label::Custom,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Label::Person => "PERSON",
            Label::Org => "ORG",
            Label::Address => "ADDRESS",
            Label::Email => "EMAIL",
            Label::Phone => "PHONE",
            Label::Iban => "IBAN",
            Label::TaxId => "TAX_ID",
            Label::Passport => "PASSPORT",
            Label::IdNumber => "ID_NUMBER",
            Label::CaseNo => "CASE_NO",
            Label::DateOfBirth => "DATE_OF_BIRTH",
            Label::BirthPlace => "BIRTH_PLACE",
            Label::Nationality => "NATIONALITY",
            Label::Custom => "CUSTOM",
        }
    }

    /// Human-readable name for the UI.
    pub fn display(self) -> &'static str {
        match self {
            Label::Person => "Name",
            Label::Org => "Organisation",
            Label::Address => "Address",
            Label::Email => "E-mail",
            Label::Phone => "Phone number",
            Label::Iban => "Bank account (IBAN)",
            Label::TaxId => "Tax number",
            Label::Passport => "Passport number",
            Label::IdNumber => "ID / insurance number",
            Label::CaseNo => "Reference number",
            Label::DateOfBirth => "Date of birth",
            Label::BirthPlace => "Place of birth",
            Label::Nationality => "Nationality",
            Label::Custom => "Hidden by you",
        }
    }

    pub fn parse(s: &str) -> Option<Label> {
        let s = s.trim().to_ascii_uppercase().replace([' ', '-'], "_");
        let alias = match s.as_str() {
            "NAME" => "PERSON",
            "ORGANISATION" | "ORGANIZATION" | "COMPANY" => "ORG",
            "ID" | "ID_CARD" | "SOCIAL_SECURITY" | "INSURANCE_NUMBER" | "RESIDENCE_PERMIT" => "ID_NUMBER",
            "PASSPORT_NUMBER" => "PASSPORT",
            "ACCOUNT" | "CUSTOMER_NUMBER" | "REFERENCE" | "CASE_NUMBER" | "CONTRACT_NUMBER" => "CASE_NO",
            "DOB" | "BIRTHDATE" | "BIRTH_DATE" => "DATE_OF_BIRTH",
            "PLACE_OF_BIRTH" | "BIRTHPLACE" => "BIRTH_PLACE",
            "TAX" | "TAX_NUMBER" => "TAX_ID",
            "PHONE_NUMBER" | "TELEPHONE" => "PHONE",
            other => other,
        };
        Label::ALL.into_iter().find(|l| l.as_str() == alias)
    }

    /// Values that are mostly digits/codes: compare them with spaces,
    /// dashes and slashes stripped, because OCR and people format them
    /// differently.
    pub fn is_numeric(self) -> bool {
        matches!(
            self,
            Label::Iban
                | Label::Phone
                | Label::TaxId
                | Label::Passport
                | Label::IdNumber
                | Label::CaseNo
                | Label::DateOfBirth
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Regex,
    LocalLlm,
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
    pub label_name: &'static str,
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

// ------------------------------------------------------- labelled fields --

#[derive(Clone, Copy)]
enum Kind {
    /// Number/code: tokens with digits or short capitals ("65 140798 M 012").
    Code,
    /// 1-3 capitalised words.
    Name,
    /// One word, any case ("indisch").
    Word,
    /// A date ("14.07.1998", "14. Juli 1998").
    Date,
}

/// (context words, label, value kind). Matched case-insensitively; "ä"
/// may be "a" (OCR), the colon after the word is optional.
const FIELDS: &[(&str, Label, Kind)] = &[
    (r"reisepass(?:[- ]?(?:nr|nummer|no)\.?)?|pass(?:[- ]?nr\.?|nummer)|passport(?:[ -]?(?:no|nr|number|#)\.?)?|dokumentennummer|document (?:no\.?|number)", Label::Passport, Kind::Code),
    (r"(?:personal)?ausweis(?:[- ]?(?:nr|nummer)\.?)?|personalausweisnummer|id[- ]?(?:card )?(?:no\.?|nr\.?|number|nummer)|identity card(?: no\.?| number)?|aufenthaltstitel[- ]?(?:nr\.?|nummer)|aufenthaltserlaubnis[- ]?(?:nr\.?|nummer)|eat[- ]?(?:nr\.?|nummer)|visum(?:[- ]?(?:nr\.?|nummer))|visa (?:no\.?|number)|sozialversicherungs[- ]?(?:nr\.?|nummer)|rentenversicherungs[- ]?(?:nr\.?|nummer)|sv[- ]?(?:nr\.?|nummer)|kranken(?:versicherten|kassen)?[- ]?(?:nr\.?|nummer)|versicherten[- ]?(?:nr\.?|nummer)|social security (?:no\.?|number)|national insurance (?:no\.?|number)|f[üu]hrerschein[- ]?(?:nr\.?|nummer)|azr[- ]?(?:nr\.?|nummer)|matrikel[- ]?(?:nr\.?|nummer)|student id|personal[- ]?(?:nr\.?|nummer)|mitarbeiter[- ]?(?:nr\.?|nummer)", Label::IdNumber, Kind::Code),
    (r"steuer[- ]?id|steuer[- ]?identifikationsnummer|steuerliche identifikationsnummer|identifikationsnummer|idnr\.?|tax id|steuer[- ]?(?:nr\.?|nummer)", Label::TaxId, Kind::Code),
    (r"aktenzeichen|az\.|gesch[äa]fts[- ]?zeichen|unser zeichen|ihr zeichen|kassenzeichen|buchungszeichen|kunden[- ]?(?:nr\.?|nummer)|beitrags[- ]?(?:nr\.?|nummer)|vertrags[- ]?(?:nr\.?|nummer)|mietvertrags[- ]?(?:nr\.?|nummer)|mitglieds[- ]?(?:nr\.?|nummer)|versicherungs[- ]?(?:nr\.?|nummer)|referenz(?:[- ]?(?:nr\.?|nummer))?|vorgangs[- ]?(?:nr\.?|nummer)|antrags[- ]?(?:nr\.?|nummer)|rechnungs[- ]?(?:nr\.?|nummer)|bestell[- ]?(?:nr\.?|nummer)|z[äa]hler[- ]?(?:nr\.?|nummer)|vertragskonto|objekt[- ]?(?:nr\.?|nummer)|wohnungs[- ]?(?:nr\.?|nummer)|bg[- ]?(?:nr\.?|nummer)|nummer der bedarfsgemeinschaft|kfz[- ]?kennzeichen|kennzeichen|reference(?: no\.?| number)?|case (?:no\.?|number)|file (?:no\.?|number)|customer (?:no\.?|number)|account (?:no\.?|number)|employee (?:id|no\.?|number)|staff (?:id|no\.?|number)|personal[- ]?(?:nr\.?|nummer)|mitarbeiter[- ]?(?:nr\.?|nummer)|personalnummer", Label::CaseNo, Kind::Code),
    (r"geburtsdatum|geb\.|geboren am|date of birth|birth date|dob", Label::DateOfBirth, Kind::Date),
    (r"geburtsort|geboren in|place of birth|birthplace", Label::BirthPlace, Kind::Name),
    (r"staatsangeh[öo]rigkeit|nationalit[äa]t|nationality|citizenship", Label::Nationality, Kind::Word),
    (r"vor- und nachname|vor- und zuname|familienname|nachname|vorname|vornamen|geburtsname|name|surname|given names?|first name|last name|full name|mieter(?:in)?|vermieter(?:in)?|antragsteller(?:in)?|absender(?:in)?|empf[äa]nger(?:in)?|kontoinhaber(?:in)?|ansprechpartner(?:in)?|sachbearbeiter(?:in)?|unterzeichner(?:in)?|patient(?:in)?|versicherte[r]?|account holder|applicant|tenant|landlord", Label::Person, Kind::Name),
];

static FIELD_RES: LazyLock<Vec<(Regex, Label, Kind)>> = LazyLock::new(|| {
    FIELDS
        .iter()
        .map(|(words, label, kind)| {
            // Word boundary before; separator after (colon optional, OCR).
            (re(&format!(r"(?i)(?:^|[^\p{{L}}])(?:{words})[ \t]*[:.(]?[ \t]*")), *label, *kind)
        })
        .collect()
});

static CODE_TOKEN: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Z0-9][A-Za-z0-9/.\-<]*$"));
static NAME_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"^[{UP}][\p{{L}}'’]*(?:-[{UP}][\p{{L}}'’]*)?$")));
static WORD_TOKEN: LazyLock<Regex> = LazyLock::new(|| re(r"^[\p{L}][\p{L}\-]+$"));
static DATE_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^\d{1,2}\.?[ \t]?(?:\d{1,2}\.?|[A-Za-zÄäÖöÜü]{3,9}\.?)[ \t]?\d{2,4}")
});

/// Read a value of `kind` starting at `pos`, on the same line.
fn read_value(text: &str, pos: usize, kind: Kind) -> Option<(usize, usize)> {
    let line_end = text[pos..].find('\n').map(|i| pos + i).unwrap_or(text.len());
    let line = &text[pos..line_end];
    match kind {
        Kind::Date => DATE_VALUE.find(line).map(|m| (pos + m.start(), pos + m.end())),
        Kind::Code | Kind::Name | Kind::Word => {
            let mut end = pos;
            let mut count = 0;
            let mut has_digit = false;
            let max = match kind {
                Kind::Code => 6,
                Kind::Name => 3,
                _ => 1,
            };
            let mut offset = 0;
            for raw in line.split(' ') {
                let tok_start = pos + offset;
                offset += raw.len() + 1;
                if raw.is_empty() {
                    break; // double space ends the value
                }
                let tok = raw.trim_end_matches([',', ';', ')', '.']);
                let stop_after = tok.len() != raw.len(); // punctuation ends the value
                let ok = match kind {
                    Kind::Code => {
                        CODE_TOKEN.is_match(tok)
                            && (tok.chars().any(|c| c.is_ascii_digit())
                                || (tok.chars().count() <= 4 && tok.chars().all(|c| c.is_ascii_uppercase())))
                    }
                    Kind::Name => NAME_TOKEN.is_match(tok) && !NOT_NAMES.contains(&tok) && !NOT_NAME_SECOND.contains(&tok),
                    _ => WORD_TOKEN.is_match(tok),
                };
                if !ok || tok.is_empty() {
                    break;
                }
                has_digit |= tok.chars().any(|c| c.is_ascii_digit());
                end = tok_start + tok.len();
                count += 1;
                if count >= max || stop_after {
                    break;
                }
            }
            if count == 0 || (matches!(kind, Kind::Code) && !has_digit) {
                return None;
            }
            // A trailing capital-only token ("M") belongs only if a digit
            // group follows it; trim a dangling one.
            let v = &text[pos..end];
            let v = v.trim_end();
            Some((pos, pos + v.len()))
        }
    }
}

// ---------------------------------------------------------------- shapes --

static IBAN: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b[A-Z]{2}\d{2}(?:[ ]?[A-Z0-9]{4}){2,7}(?:[ ]?[A-Z0-9]{1,3})?\b"));
static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b"));
static PHONE: LazyLock<Regex> = LazyLock::new(|| re(r"(?:\+\d{2}|00\d{2}|\b0)[1-9][\d \t/()-]{5,18}\d"));
static PHONE_CTX: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)(?:tel\.?|telefon|mobil|handy|fax|phone|mobile)[ \t]*:?[ \t]*(\+?[\d][\d \t/()-]{5,18}\d)")
});
static TAX_ID_11: LazyLock<Regex> = LazyLock::new(|| re(r"\b\d{2} ?\d{3} ?\d{3} ?\d{3}\b"));
static STEUERNUMMER: LazyLock<Regex> = LazyLock::new(|| re(r"\b\d{2,3}/\d{3,4}/\d{4,5}\b"));
/// German social security number: 12 characters, letter in position 9.
static SOZIALVERS: LazyLock<Regex> = LazyLock::new(|| re(r"\b\d{2}[ ]?\d{6}[ ]?[A-Z][ ]?\d{3}\b"));
/// Passport/ID machine-readable zone lines.
static MRZ: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^[A-Z0-9<]{25,44}$"));
/// Mixed letter/digit codes like "Z4819275" or "Y3KLOP7R4": typical for
/// document numbers. Flagged "check me".
static ALNUM_CODE: LazyLock<Regex> = LazyLock::new(|| re(r"\b[A-Z0-9]{7,12}\b"));
static STREET: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"\b(?:[{UP}][{LO}]+[- ])?[{UP}][{LO}]*(?:straße|strasse|str\.|weg|allee|platz|gasse|ring|damm|ufer|chaussee|steig|pfad|markt)[ \t]+\d+[ \t]?[a-zA-Z]?\b|\b[{UP}][{LO}]+er[ \t]+(?:Straße|Strasse|Str\.|Weg|Allee|Platz|Ring|Damm|Markt)[ \t]+\d+[ \t]?[a-zA-Z]?\b|\b(?:[{UP}][{LO}]+-){{1,3}}(?:Straße|Strasse|Str\.|Weg|Allee|Platz|Ring|Damm|Ufer)[ \t]+\d+[ \t]?[a-zA-Z]?(?:[ \t]?-[ \t]?\d+)?\b"
    ))
});
static POSTCODE_CITY: LazyLock<Regex> =
    LazyLock::new(|| re(&format!(r"\b\d{{5}}[ \t]+[{UP}][{LO}]+(?:[- ][{UP}][{LO}]+)?")));
static FLOOR: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\b(?:\d\.\s?(?:OG|Obergeschoss|Etage)(?:\s+(?:links|rechts|mitte))?|(?:Vorderhaus|Hinterhaus|Seitenflügel)(?:,?\s*\d\.\s?OG)?|(?:WE|Wohnung)\s+(?:Nr\.\s*)?\d+[a-z]?)\b")
});
static PERSON_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"\b(?:Herrn?|Frau|Hr\.|Fr\.|Mr\.?|Mrs\.?|Ms\.?|Miss|Mx\.?)[ \t]+(?:(?:Dr\.|Prof\.)[ \t]+)*((?:[{UP}]\.[ \t]?|[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?[ \t]+){{0,2}}[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?)"
    ))
});
/// A name right after a role word: "Hausmeister Dariusz Nowak",
/// "Ihr Mitbewohner Kofi Mensah", "Tochter Mia", "Rechtsanwältin Dr. Klein".
static PERSON_ROLE: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"\b(?:Hausmeister(?:in)?|Mitbewohner(?:in)?|Nachbar(?:in)?|Untermieter(?:in)?|Hauptmieter(?:in)?|Mitmieter(?:in)?|Ehemann|Ehefrau|Ehegatte|Ehegattin|Lebenspartner(?:in)?|Partner(?:in)?|Freund(?:in)?|Tochter|Sohn|Kind|Bruder|Schwester|Mutter|Vater|Onkel|Tante|Kolleg(?:e|in)|Leiter(?:in)?|Zeug(?:e|in)|Arzt|Ärztin|Betreuer(?:in)?|Vormund|Vertreter(?:in)?|Bevollmächtigte[rn]?|Rechtsanwalt|Rechtsanwältin|Anwalt|Anwältin|Steuerberater(?:in)?|Mitarbeiter(?:in)?|Sachbearbeiter(?:in)?|Ansprechpartner(?:in)?|Eigentümer(?:in)?|Vermieter(?:in)?|Mieter(?:in)?|Bürge|Bürgin|flatmate|roommate|neighbou?r|landlord|tenant|caretaker|daughter|son|husband|wife|partner)s?[ \t]+(?:(?:Dr\.|Prof\.)[ \t]+)?((?:[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?)(?:[ \t]+[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?)?)"
    ))
});
/// A signature on one line: "i. A. Weiß", "i.A. Petra Lehmann".
static PERSON_IA: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(r"(?m)\bi\.[ \t]?A\.[ \t]+((?:[{UP}][{LO}]+[ \t]+)?[{UP}][{LO}]+(?:-[{UP}][{LO}]+)?)[ \t]*$"))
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
    "Postanschrift", "Öffnungszeiten", "Im", "Auftrag", "Team", "Kundenservice", "Sprechzeiten",
    "Gläubiger", "Vermieter", "Mieter", "Herrn", "Herr", "Herm", "Frau", "Verlängerung",
    "Anforderung", "Einladung", "Zahlungserinnerung", "Betriebskostenabrechnung", "Rückzahlung",
    "Mieterhöhungsverlangen", "Dear", "Sincerely", "Regards", "Kind", "Best", "Yours",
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
    "Geburtsdatum", "Geburtsort", "Staatsangehörigkeit", "Datum", "Tel", "Telefon", "E-Mail",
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

    // 1. Labelled fields.
    for (r, label, kind) in FIELD_RES.iter() {
        for m in r.find_iter(text) {
            if let Some((s, e)) = read_value(text, m.end(), *kind) {
                push(&mut hits, s, e, *label, 0.92, false);
            }
        }
    }

    // 2. Shapes.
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
        if steuer_id_valid(m.as_str()) {
            push(&mut hits, m.start(), m.end(), Label::TaxId, 0.97, false);
        }
    }
    for m in STEUERNUMMER.find_iter(text) {
        push(&mut hits, m.start(), m.end(), Label::TaxId, 0.85, false);
    }
    for m in SOZIALVERS.find_iter(text) {
        push(&mut hits, m.start(), m.end(), Label::IdNumber, 0.9, false);
    }
    for m in MRZ.find_iter(text) {
        if m.as_str().contains('<') {
            push(&mut hits, m.start(), m.end(), Label::Passport, 0.95, false);
        }
    }
    for m in ALNUM_CODE.find_iter(text) {
        let s = m.as_str();
        let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
        let letters = s.chars().filter(|c| c.is_ascii_uppercase()).count();
        if digits >= 3 && letters >= 1 {
            push(&mut hits, m.start(), m.end(), Label::IdNumber, 0.6, true);
        }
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

    // 3. Letter layout.
    for c in PERSON_TITLE.captures_iter(text) {
        let g = c.get(1).unwrap();
        // "Frau Schmidts Wohnung": German nouns are capitalised, so a second
        // word from this list is not part of the name.
        let mut end = g.end();
        let words: Vec<&str> = g.as_str().split([' ', '\t']).filter(|w| !w.is_empty()).collect();
        if words.len() == 2 && NOT_NAME_SECOND.contains(&words[1]) {
            end = g.start() + words[0].len();
        }
        if !NOT_NAMES.contains(&words[0]) {
            push(&mut hits, g.start(), end, Label::Person, 0.9, false);
        }
    }
    for c in PERSON_IA.captures_iter(text) {
        let g = c.get(1).unwrap();
        push(&mut hits, g.start(), g.end(), Label::Person, 0.8, false);
    }
    for c in PERSON_ROLE.captures_iter(text) {
        let g = c.get(1).unwrap();
        let words: Vec<&str> = g.as_str().split([' ', '\t']).filter(|w| !w.is_empty()).collect();
        if NOT_NAMES.contains(&words[0]) || NOT_NAME_SECOND.contains(&words[0]) || matches!(words[0], "Herr" | "Herrn" | "Frau") {
            continue;
        }
        let end = if words.len() == 2 && (NOT_NAME_SECOND.contains(&words[1]) || NOT_NAMES.contains(&words[1])) {
            g.start() + words[0].len()
        } else {
            g.end()
        };
        push(&mut hits, g.start(), end, Label::Person, 0.85, false);
    }
    for h in &mut hits {
        (h.start, h.end) = trim_span(text, h.start, h.end);
    }
    // "Vermieter: Wohnbau Spree GmbH" is a company, not a person.
    let orgs: Vec<(usize, usize)> = hits.iter().filter(|h| h.label == Label::Org).map(|h| (h.start, h.end)).collect();
    hits.retain(|h| h.label != Label::Person || orgs.iter().all(|&(s, e)| h.end <= s || h.start >= e));
    detect_name_lines(text, &hits.clone(), &mut hits);

    let merged = merge(hits);
    extend_first_names(text, merged)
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
        if g.as_str().split_whitespace().any(|w| NOT_NAMES.contains(&w) || NOT_NAME_SECOND.contains(&w)) {
            continue;
        }
        let next_is_address = lines
            .iter()
            .skip(i + 1)
            .find(|(_, l)| !l.trim().is_empty())
            .is_some_and(|&(s, l)| is_address_line(s, l.len()));
        let after_closing = lines[..i]
            .iter()
            .rev()
            .filter(|(_, l)| !l.trim().is_empty())
            .take(2) // "Mit freundlichen Grüßen" / "Im Auftrag" / name
            .any(|(_, l)| {
                let l = l.to_lowercase();
                l.contains("grüße") || l.contains("grüßen") || l.contains("gruß") || l.contains("regards")
                    || l.contains("sincerely") || l.contains("auftrag") || l.contains("i. a.") || l.contains("i.a.")
            });
        if next_is_address || after_closing {
            push(hits, start + g.start(), start + g.end(), Label::Person, 0.7, true);
        }
    }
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
            if NOT_NAMES.contains(&word)
                || NOT_NAME_SECOND.contains(&word)
                || matches!(word, "Sehr" | "Liebe" | "Lieber" | "Geehrte" | "Geehrter" | "Hallo")
            {
                continue;
            }
            extra.push(Hit {
                start: first.start(),
                end: c.get(0).unwrap().end(),
                label: Label::Person,
                score: 0.75,
                uncertain: true,
            });
        }
    }
    hits.extend(extra);
    merge(hits)
}

fn priority(label: Label) -> u8 {
    match label {
        Label::Custom => 7,
        Label::Iban | Label::Email | Label::Passport => 6,
        Label::TaxId | Label::IdNumber | Label::DateOfBirth => 5,
        Label::CaseNo => 4,
        Label::Person | Label::BirthPlace | Label::Nationality => 3,
        Label::Address | Label::Org => 2,
        Label::Phone => 1,
    }
}

/// Resolve overlaps: confident beats uncertain, then priority, then length.
pub fn merge(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.sort_by(|a, b| {
        a.uncertain
            .cmp(&b.uncertain)
            .then(priority(b.label).cmp(&priority(a.label)))
            .then((b.end - b.start).cmp(&(a.end - a.start)))
            .then(b.score.total_cmp(&a.score))
    });
    let mut kept: Vec<Hit> = Vec::new();
    for h in hits {
        if kept.iter().all(|k| h.end <= k.start || h.start >= k.end) {
            kept.push(h);
        } else if let Some(k) = kept.iter_mut().find(|k| k.start == h.start && k.end == h.end) {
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

    fn has(found: &[(String, Label)], s: &str, l: Label) -> bool {
        found.iter().any(|(t, x)| t == s && *x == l)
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
        assert!(has(&found, "Anna Schmidt", Label::Person), "{:?}", found.iter().map(|f| &f.0).collect::<Vec<_>>());
        assert!(has(&found, "DE89 3704 0044 0532 0130 00", Label::Iban));
        assert!(has(&found, "86 095 742 719", Label::TaxId));
        assert!(has(&found, "12 K 345/26", Label::CaseNo));
        assert!(has(&found, "anna.schmidt@example.de", Label::Email));
        assert!(has(&found, "030 1234567", Label::Phone));
        assert!(has(&found, "Musterstraße 12", Label::Address));
        assert!(has(&found, "10115 Berlin", Label::Address));
        assert!(has(&found, "03.04.1999", Label::DateOfBirth));
    }

    #[test]
    fn identity_documents_with_ocr_slips() {
        // As read by OCR from a phone photo: missing colons, "a" for "ä", O for 0.
        let t = "Geschaftszeichen: LEA-IV-2231/26\nReisepass-Nr.: Z4819275\nAufenthaltstitel-Nr Y3KLOP7R4\nGeburtsdatum: 14.07.1998, Geburtsort Pune\nStaatsangehörigkeit indisch\nIhre Sozialversicherungsnummer 65 140798 M 012 ist uns bekannt\nPassport No. C01X00T47\nP<DEUMUSTERMANN<<ERIKA<<<<<<<<<<<<<<<<<<<<<<";
        let found = labels(t);
        let dbg = found.iter().map(|f| format!("{:?}={}", f.1, f.0)).collect::<Vec<_>>();
        assert!(has(&found, "LEA-IV-2231/26", Label::CaseNo), "{dbg:?}");
        assert!(has(&found, "Z4819275", Label::Passport), "{dbg:?}");
        assert!(has(&found, "Y3KLOP7R4", Label::IdNumber), "{dbg:?}");
        assert!(has(&found, "14.07.1998", Label::DateOfBirth), "{dbg:?}");
        assert!(has(&found, "Pune", Label::BirthPlace), "{dbg:?}");
        assert!(has(&found, "indisch", Label::Nationality), "{dbg:?}");
        assert!(has(&found, "65 140798 M 012", Label::IdNumber), "{dbg:?}");
        assert!(has(&found, "C01X00T47", Label::Passport), "{dbg:?}");
        assert!(found.iter().any(|(t, l)| t.starts_with("P<DEU") && *l == Label::Passport), "{dbg:?}");
    }

    #[test]
    fn form_fields_and_english() {
        let t = "Vorname: Arjun\nNachname: Mehta\nDate of birth: 14 July 1998\nNationality: Indian\nDear Mr Smith,\nPhone: +44 20 7946 0958";
        let found = labels(t);
        let dbg = found.iter().map(|f| format!("{:?}={}", f.1, f.0)).collect::<Vec<_>>();
        assert!(has(&found, "Arjun", Label::Person), "{dbg:?}");
        assert!(has(&found, "Mehta", Label::Person), "{dbg:?}");
        assert!(has(&found, "14 July 1998", Label::DateOfBirth), "{dbg:?}");
        assert!(has(&found, "Indian", Label::Nationality), "{dbg:?}");
        assert!(has(&found, "Smith", Label::Person), "{dbg:?}");
        assert!(found.iter().any(|(t, l)| t.contains("7946") && *l == Label::Phone), "{dbg:?}");
    }

    #[test]
    fn unseen_letter_gaps() {
        let t = "Herrn Nguyen Van Minh\nIhres Vermieters Jürgen Albrecht fehlt. Ihr Geburtsdatum (02.02.2001) ist erfasst.\nEmployee ID: BL-00417\nMit freundlichen Grüßen\ni. A. Weiß\n";
        let found: Vec<(String, Label)> = detect(t).into_iter().map(|h| (t[h.start..h.end].to_string(), h.label)).collect();
        for (want, label) in [("Nguyen Van Minh", Label::Person), ("Jürgen Albrecht", Label::Person), ("02.02.2001", Label::DateOfBirth), ("BL-00417", Label::CaseNo), ("Weiß", Label::Person)] {
            assert!(found.iter().any(|(t, l)| t == want && *l == label), "missed {want}: {found:?}");
        }
    }

    #[test]
    fn names_after_role_words() {
        let t = "Laut Hausmeister Dariusz Nowak wohnt bei Ihnen Ihr Mitbewohner Kofi Mensah, der nicht im Mietvertrag steht. Ihre Tochter Mia besucht die Kita. Ihr Vermieter Wohnbau Spree GmbH.";
        let found = labels(t);
        let dbg = found.iter().map(|f| format!("{:?}={}", f.1, f.0)).collect::<Vec<_>>();
        assert!(has(&found, "Dariusz Nowak", Label::Person), "{dbg:?}");
        assert!(has(&found, "Kofi Mensah", Label::Person), "{dbg:?}");
        assert!(has(&found, "Mia", Label::Person), "{dbg:?}");
        assert!(!found.iter().any(|(t, l)| t.contains("Wohnbau") && *l == Label::Person), "{dbg:?}");
    }

    #[test]
    fn address_block_and_signature() {
        let t = "Anna Schmidt\nMusterstraße 12\n10115 Berlin\n\nMit freundlichen Grüßen\nIm Auftrag\n\nKlaus Becker\n";
        let found = labels(t);
        assert!(has(&found, "Anna Schmidt", Label::Person));
        assert!(has(&found, "Klaus Becker", Label::Person));
        assert!(!found.iter().any(|(t, _)| t == "Im Auftrag"));
    }

    #[test]
    fn keeps_amounts_deadlines_and_laws() {
        let t = "Bitte zahlen Sie 450,00 EUR bis zum 15.01.2027 gemäß § 558 BGB. Der Bescheid vom 03.12.2026 gilt.";
        assert!(detect(t).is_empty(), "{:?}", labels(t).iter().map(|f| &f.0).collect::<Vec<_>>());
    }
}
