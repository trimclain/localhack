//! One document session: entities, placeholders and the private key map.

use crate::detect::{self, Entity, Hit, Label, Source};
use crate::sentences;
use regex::Regex;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::LazyLock;

static DATE_LIKE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,2}\.\s?\d{1,2}\.\s?\d{2,4}$|^\d{1,2}\.\s?[A-Za-zÄäÖöÜü]+\s\d{4}$").unwrap());

/// A sensitive value found in text that is about to leave. Carries the
/// entity id and label only, never the value.
#[derive(Clone, Debug, Serialize)]
pub struct Leak {
    pub entity_id: usize,
    pub label: Label,
    pub placeholder: String,
}

#[derive(Clone, Serialize)]
pub struct Restored {
    pub text: String,
    /// Placeholder-like tokens in the reply that match no known placeholder.
    pub unmatched: Vec<String>,
}

pub struct Session {
    original_text: String,
    entities: Vec<Entity>,
    /// "[PERSON_1]" -> "Anna Schmidt". Never serialised, logged or persisted.
    key_map: HashMap<String, String>,
    /// Surface forms per placeholder ("Frau Schmidt", "Schmidt", ...).
    variants: HashMap<String, Vec<String>>,
    counters: HashMap<Label, usize>,
}

// Deliberately no Debug/Serialize impl: the key map must not leak by accident.

impl Session {
    pub fn new(text: &str) -> Session {
        let mut s = Session {
            original_text: text.to_string(),
            entities: Vec::new(),
            key_map: HashMap::new(),
            variants: HashMap::new(),
            counters: HashMap::new(),
        };
        let hits = detect::detect(text);
        for h in hits {
            s.add_hit(text, &h, Source::Regex);
        }
        s
    }

    pub fn original_text(&self) -> &str {
        &self.original_text
    }

    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    /// Placeholder for a surface form, reusing an existing one when the same
    /// value (or, for people, the same surname) was seen before.
    fn placeholder_for(&mut self, label: Label, value: &str) -> String {
        let norm = normalise(label, value);
        for e in &self.entities {
            if e.label == label && normalise(label, &e.text) == norm {
                return e.placeholder.clone();
            }
        }
        if label == Label::Person {
            // "Nguyen" alone after "Nguyen Van Minh" (family name first): same person.
            if !value.trim().contains(' ') && value.chars().count() >= 3 {
                let v = value.trim().to_lowercase();
                for e in &self.entities {
                    if e.label == Label::Person && e.text.split_whitespace().any(|w| w.to_lowercase() == v) {
                        return e.placeholder.clone();
                    }
                }
            }
            if let Some(surname) = surname(value) {
                for e in &self.entities {
                    if e.label == Label::Person && surname_of(&e.text) == Some(surname.to_lowercase()) {
                        return e.placeholder.clone();
                    }
                }
            }
        }
        let n = self.counters.entry(label).or_insert(0);
        *n += 1;
        format!("[{}_{}]", label.as_str(), n)
    }

    fn add_hit(&mut self, text: &str, h: &Hit, source: Source) {
        let mut h = h.clone();
        // Genitive "Schmidts" of a known "Schmidt": keep the "s" outside.
        let raw = &text[h.start..h.end];
        if h.label == Label::Person && raw.ends_with('s') {
            let stem = surname_of(&raw[..raw.len() - 1]);
            if self.entities.iter().any(|e| e.label == Label::Person && surname_of(&e.text) == stem) {
                h.end -= 1;
            }
        }
        let value = text[h.start..h.end].to_string();
        let placeholder = self.placeholder_for(h.label, &value);
        // Canonical value for restore: the longest form seen.
        let canon = self.key_map.entry(placeholder.clone()).or_insert_with(|| value.clone());
        if value.len() > canon.len() {
            *canon = value.clone();
        }
        let vars = self.variants.entry(placeholder.clone()).or_default();
        for v in variants(h.label, &value) {
            if !vars.iter().any(|x| x.eq_ignore_ascii_case(&v)) {
                vars.push(v);
            }
        }
        let id = self.entities.len();
        self.entities.push(Entity {
            id,
            text: value,
            label: h.label,
            label_name: h.label.display(),
            start: h.start,
            end: h.end,
            score: h.score,
            source,
            placeholder,
            uncertain: h.uncertain,
            hidden: true,
        });
    }

    pub fn set_hidden(&mut self, id: usize, hidden: bool) -> bool {
        // Hiding/unhiding applies to every mention sharing the placeholder,
        // otherwise the other mentions would still give the value away.
        let Some(ph) = self.entities.get(id).map(|e| e.placeholder.clone()) else { return false };
        for e in self.entities.iter_mut().filter(|e| e.placeholder == ph) {
            e.hidden = hidden;
        }
        true
    }

    /// The user marks extra text to hide. Every occurrence is covered.
    pub fn add_custom(&mut self, value: &str, label: Label) -> Option<usize> {
        let value = value.trim();
        if value.chars().count() < 2 {
            return None;
        }
        let text = self.original_text.clone();
        let (start, end) = match find_ci(&text, value).first() {
            Some(&(s, e)) => (s, e),
            None => (0, 0),
        };
        let hit = Hit { start: 0, end: value.len(), label, score: 1.0, uncertain: false };
        self.add_hit(value, &hit, Source::User);
        let id = self.entities.len() - 1;
        if end > start {
            self.entities[id].start = start;
            self.entities[id].end = end;
        }
        Some(id)
    }

    /// Add an item found by the local LLM pass. Kept only if the exact value
    /// really occurs in the letter and is not already hidden; amounts,
    /// dates (other than birth dates), laws and organisations are ignored
    /// because the answer needs them. Returns true if it was added.
    pub fn add_found(&mut self, value: &str, label: Label) -> bool {
        let value = value.trim().trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '"' | '\'' | '(' | ')'));
        if value.chars().count() < 3 || value.contains('[') || label == Label::Org {
            return false;
        }
        let lower = value.to_lowercase();
        if lower.contains("eur") || value.contains('€') || value.contains('§') || lower.contains("bgb") {
            return false;
        }
        let digits = value.chars().filter(|c| c.is_ascii_digit()).count();
        let looks_like_date = DATE_LIKE.is_match(value);
        if looks_like_date && label != Label::DateOfBirth {
            return false;
        }
        // Common words the small model sometimes flags.
        if value.split_whitespace().count() == 1 && digits == 0 && value.chars().count() < 4 {
            return false;
        }
        let text = self.original_text.clone();
        let spans = if label.is_numeric() && digits > 0 { find_numeric(&text, value) } else { find_ci(&text, value) };
        let Some(&(start, end)) = spans.first() else { return false };
        // Already covered by something hidden? Then nothing to add.
        let pseudo = self.pseudonymise(&text);
        let still_visible = if label.is_numeric() && digits > 0 {
            !find_numeric(&pseudo, value).is_empty()
        } else {
            !find_ci(&pseudo, value).is_empty()
        };
        if !still_visible {
            return false;
        }
        let hit = Hit { start, end, label, score: 0.6, uncertain: true };
        self.add_hit(&text, &hit, Source::LocalLlm);
        true
    }

    /// Detect sensitive items in the user's own question and add them, so
    /// they are replaced in the outgoing text too.
    pub fn absorb_question(&mut self, question: &str) {
        for h in detect::detect(question) {
            let value = &question[h.start..h.end];
            let known = self
                .entities
                .iter()
                .any(|e| e.label == h.label && normalise(h.label, &e.text) == normalise(h.label, value));
            if !known {
                self.add_hit(question, &h, Source::Question);
                let id = self.entities.len() - 1;
                self.entities[id].start = 0;
                self.entities[id].end = 0;
            }
        }
    }

    fn hidden_replacements(&self) -> Vec<(String, String, Label)> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for e in self.entities.iter().filter(|e| e.hidden) {
            if !seen.insert(e.placeholder.clone()) {
                continue;
            }
            for v in self.variants.get(&e.placeholder).into_iter().flatten() {
                out.push((v.clone(), e.placeholder.clone(), e.label));
            }
        }
        // Longest first, so "Anna Schmidt" wins over "Schmidt".
        out.sort_by_key(|(v, _, _)| std::cmp::Reverse(v.chars().count()));
        out
    }

    /// Replace every hidden value (all known variants, case-insensitive,
    /// whole words only) with its placeholder.
    pub fn pseudonymise(&self, text: &str) -> String {
        let mut claimed: Vec<(usize, usize, String)> = Vec::new();
        for (variant, placeholder, label) in self.hidden_replacements() {
            let matches = if label.is_numeric() {
                find_numeric(text, &variant)
            } else {
                find_ci(text, &variant)
            };
            for (s, e) in matches {
                if claimed.iter().all(|(cs, ce, _)| e <= *cs || s >= *ce) {
                    claimed.push((s, e, placeholder.clone()));
                }
            }
        }
        claimed.sort_by_key(|c| c.0);
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (s, e, ph) in claimed {
            out.push_str(&text[last..s]);
            out.push_str(&ph);
            last = e;
        }
        out.push_str(&text[last..]);
        out
    }

    /// The pseudonymised letter, split into numbered sentences.
    pub fn sentences(&self) -> Vec<String> {
        sentences::split(&self.pseudonymise(&self.original_text))
    }

    /// Scan text for every original value of every hidden entity
    /// (case-insensitive; numbers also with separators stripped).
    pub fn find_leaks(&self, outgoing: &str) -> Vec<Leak> {
        let lower = outgoing.to_lowercase();
        let compact: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
        let mut leaks = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for e in self.entities.iter().filter(|e| e.hidden) {
            if seen.contains(&e.placeholder) {
                continue;
            }
            let vars = self.variants.get(&e.placeholder).cloned().unwrap_or_default();
            let leaked = vars.iter().any(|v| {
                if e.label.is_numeric() {
                    let c: String = v.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
                    c.chars().count() >= 5 && compact.contains(&c)
                } else {
                    !find_ci(&lower, &v.to_lowercase()).is_empty()
                }
            });
            if leaked {
                seen.insert(e.placeholder.clone());
                leaks.push(Leak { entity_id: e.id, label: e.label, placeholder: e.placeholder.clone() });
            }
        }
        leaks
    }

    /// Swap placeholders in a reply back to real values. Accepts drifted
    /// forms like "[Person_1]", "[PERSON 1]" or "PERSON_1"; flags unknown ones.
    pub fn restore(&self, reply: &str) -> Restored {
        static PH: LazyLock<Regex> = LazyLock::new(|| {
            let labels = Label::ALL.iter().map(|l| l.as_str()).collect::<Vec<_>>().join("|");
            Regex::new(&format!(r"(?i)\[\s*([A-Z_]+?)[ _]?(\d+)\s*\]|\b({labels})_(\d+)\b")).unwrap()
        });
        let mut unmatched = Vec::new();
        let text = PH
            .replace_all(reply, |c: &regex::Captures| {
                let (label, num) = match (c.get(1), c.get(2), c.get(3), c.get(4)) {
                    (Some(l), Some(n), _, _) => (l.as_str(), n.as_str()),
                    (_, _, Some(l), Some(n)) => (l.as_str(), n.as_str()),
                    _ => return c[0].to_string(),
                };
                let key = format!("[{}_{}]", label.to_ascii_uppercase().trim_end_matches('_'), num);
                match self.key_map.get(&key) {
                    Some(v) => v.clone(),
                    None => {
                        unmatched.push(c[0].to_string());
                        c[0].to_string()
                    }
                }
            })
            .into_owned();
        unmatched.dedup();
        Restored { text, unmatched }
    }

    /// Counts per label, safe to log.
    pub fn summary(&self) -> String {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for e in &self.entities {
            match counts.iter_mut().find(|(l, _)| *l == e.label.as_str()) {
                Some((_, n)) => *n += 1,
                None => counts.push((e.label.as_str(), 1)),
            }
        }
        counts.iter().map(|(l, n)| format!("{n} {l}")).collect::<Vec<_>>().join(", ")
    }
}

fn normalise(label: Label, v: &str) -> String {
    if label == Label::Address {
        let l = v.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        return l.replace("straße", "str").replace("strasse", "str").replace("str.", "str");
    }
    if label.is_numeric() {
        v.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
    } else {
        v.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
    }
}

fn surname(name: &str) -> Option<&str> {
    let last = name.split_whitespace().last()?;
    (last.chars().count() >= 2 && !last.ends_with('.')).then_some(last)
}

fn surname_of(name: &str) -> Option<String> {
    surname(name).map(|s| s.to_lowercase())
}

/// Surface forms to replace for one value.
fn variants(label: Label, value: &str) -> Vec<String> {
    let mut v = vec![value.to_string()];
    match label {
        Label::Person => {
            let parts: Vec<&str> = value.split_whitespace().filter(|p| !matches!(*p, "Dr." | "Prof.")).collect();
            if let Some(last) = parts.last() {
                if parts.len() >= 2 {
                    v.push(parts.join(" "));
                    let first = parts[0];
                    if let Some(initial) = first.chars().next() {
                        v.push(format!("{initial}. {last}"));
                        v.push(format!("{initial}.{last}"));
                    }
                    if first.chars().count() >= 3 && !first.ends_with('.') {
                        v.push(first.to_string());
                    }
                }
                if last.chars().count() >= 3 {
                    v.push(last.to_string());
                }
            }
        }
        Label::Iban | Label::Phone | Label::TaxId => {
            let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
            v.push(compact);
        }
        Label::Address => {
            // "Musterstraße 12" also appears as "Musterstr. 12".
            if let Some(i) = value.find("straße") {
                v.push(format!("{}str.{}", &value[..i], &value[i + "straße".len()..]));
            }
        }
        _ => {}
    }
    v.dedup();
    v
}

/// Case-insensitive whole-word matches. A trailing genitive "s" is allowed
/// ("Schmidts"), the "s" itself is left in place.
fn find_ci(text: &str, needle: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return Vec::new();
    }
    let Ok(re) = Regex::new(&format!("(?i){}", regex::escape(needle))) else { return Vec::new() };
    re.find_iter(text)
        .filter(|m| {
            let before = text[..m.start()].chars().next_back();
            let mut after_iter = text[m.end()..].chars();
            let mut after = after_iter.next();
            if after == Some('s') {
                after = after_iter.next();
            }
            let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            boundary(before) && boundary(after)
        })
        .map(|m| (m.start(), m.end()))
        .collect()
}

/// Match a number whatever separators it is written with.
fn find_numeric(text: &str, needle: &str) -> Vec<(usize, usize)> {
    let parts: Vec<String> = needle
        .chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| regex::escape(&c.to_string()))
        .collect();
    if parts.len() < 4 {
        return find_ci(text, needle);
    }
    let pattern = format!(r"(?i)(?:^|[^0-9A-Za-z])({})(?:$|[^0-9A-Za-z])", parts.join(r"[\s./-]{0,2}"));
    let Ok(re) = Regex::new(&pattern) else { return Vec::new() };
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(c) = re.captures_at(text, pos) {
        let g = c.get(1).unwrap();
        out.push((g.start(), g.end()));
        pos = g.end();
        if pos >= text.len() {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: &str = "Anna Schmidt\nMusterstraße 12\n10115 Berlin\n\nSehr geehrte Frau Schmidt,\nIhre Miete wird erhöht. Bitte überweisen Sie auf DE89 3704 0044 0532 0130 00. Frau Schmidts Wohnung liegt in der Musterstr. 12.\n\nMit freundlichen Grüßen\n\nKlaus Becker\n";

    #[test]
    fn one_person_one_placeholder() {
        let s = Session::new(LETTER);
        let out = s.pseudonymise(LETTER);
        assert!(!out.contains("Schmidt"), "{out}");
        assert!(!out.contains("Musterstr"), "{out}");
        assert!(out.contains("Frau [PERSON_1]s Wohnung"), "{out}");
        assert!(out.contains("[PERSON_2]"), "{out}");
        assert!(out.contains("[IBAN_1]"));
        assert!(s.find_leaks(&out).is_empty());
    }

    #[test]
    fn leak_check_catches_reformatted_numbers() {
        let s = Session::new(LETTER);
        let leaks = s.find_leaks("Please pay to DE89370400440532013000 soon");
        assert_eq!(leaks.len(), 1);
        assert_eq!(leaks[0].label, Label::Iban);
        assert!(!s.find_leaks("frau SCHMIDT").is_empty());
    }

    #[test]
    fn unhide_lets_value_through() {
        let mut s = Session::new(LETTER);
        let id = s.entities().iter().find(|e| e.label == Label::Person && e.text == "Klaus Becker").unwrap().id;
        s.set_hidden(id, false);
        assert!(s.pseudonymise(LETTER).contains("Klaus Becker"));
    }

    #[test]
    fn restore_is_tolerant_and_flags_unknown() {
        let s = Session::new(LETTER);
        let r = s.restore("Dear [Person_1], reply to [PERSON 2] about PERSON_1 and [PERSON_9].");
        assert_eq!(r.text, "Dear Anna Schmidt, reply to Klaus Becker about Anna Schmidt and [PERSON_9].");
        assert_eq!(r.unmatched, vec!["[PERSON_9]".to_string()]);
    }

    #[test]
    fn custom_and_question_items() {
        let mut s = Session::new(LETTER);
        s.add_custom("Berlin", Label::Custom);
        s.absorb_question("Kann ich anna@example.org angeben?");
        let q = s.pseudonymise("Ist Berlin teuer? Kann ich anna@example.org angeben?");
        assert!(!q.contains("Berlin") && !q.contains("anna@example.org"), "{q}");
    }
}
