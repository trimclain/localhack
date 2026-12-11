//! Lemonade client: the local model does the core AI jobs.
//!
//! Hard-limited to loopback addresses: this crate can never reach the
//! internet, whatever is configured.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::LazyLock;
use std::time::Duration;

#[derive(Debug)]
pub enum LocalError {
    NotLoopback(String),
    Http(String),
    BadReply(String),
}

impl std::fmt::Display for LocalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LocalError::NotLoopback(u) => write!(f, "refusing non-local Lemonade URL: {u}"),
            LocalError::Http(e) => write!(f, "Lemonade request failed: {e}"),
            LocalError::BadReply(e) => write!(f, "unexpected reply from local model: {e}"),
        }
    }
}

impl std::error::Error for LocalError {}

#[derive(Clone)]
pub struct LemonadeClient {
    base_url: String,
    pub model: String,
    http: reqwest::Client,
}

#[derive(Clone, Serialize)]
pub struct Status {
    pub reachable: bool,
    pub model: String,
    pub model_loaded: Option<String>,
    pub base_url: String,
}

impl LemonadeClient {
    pub fn new(base_url: &str, model: &str) -> Result<Self, LocalError> {
        let url = reqwest::Url::parse(base_url).map_err(|_| LocalError::NotLoopback(base_url.into()))?;
        let host_ok = match url.host() {
            Some(url::Host::Domain(d)) => d == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        if !host_ok || url.scheme() != "http" {
            return Err(LocalError::NotLoopback(base_url.into()));
        }
        let http = reqwest::Client::builder()
            .no_proxy() // never route local traffic through a proxy
            .timeout(Duration::from_secs(300)) // first call loads the model
            .build()
            .map_err(|e| LocalError::Http(e.to_string()))?;
        Ok(Self { base_url: base_url.trim_end_matches('/').to_string(), model: model.to_string(), http })
    }

    pub async fn status(&self) -> Status {
        let res = self
            .http
            .get(format!("{}/health", self.base_url))
            .timeout(Duration::from_secs(3))
            .send()
            .await;
        let body: Option<Value> = match res {
            Ok(r) => r.json().await.ok(),
            Err(_) => None,
        };
        Status {
            reachable: body.is_some(),
            model: self.model.clone(),
            model_loaded: body.as_ref().and_then(|b| b["model_loaded"].as_str().map(String::from)),
            base_url: self.base_url.clone(),
        }
    }

    /// Ask Lemonade to load the model now, so the first real call is fast.
    pub async fn load(&self) -> Result<(), LocalError> {
        self.http
            .post(format!("{}/load", self.base_url))
            .json(&json!({ "model_name": self.model }))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| LocalError::Http(e.to_string()))?;
        Ok(())
    }

    /// One chat completion. `schema` constrains the output to JSON.
    pub async fn chat(
        &self,
        system: &str,
        user: &str,
        schema: Option<Value>,
        max_tokens: u32,
    ) -> Result<String, LocalError> {
        let mut body = json!({
            "model": self.model,
            "temperature": 0,
            "max_tokens": max_tokens,
            "messages": [
                { "role": "system", "content": system },
                // Qwen3: switch off the slow "thinking" phase.
                { "role": "user", "content": format!("{user} /no_think") }
            ]
        });
        if let Some(schema) = schema {
            body["response_format"] =
                json!({ "type": "json_schema", "json_schema": { "name": "reply", "schema": schema } });
        }
        let resp: Value = self
            .http
            .post(format!("{}/chat/completions", self.base_url))
            .json(&body)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| LocalError::Http(e.to_string()))?
            .json()
            .await
            .map_err(|e| LocalError::BadReply(e.to_string()))?;
        let content = resp["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| LocalError::BadReply("no content".into()))?;
        Ok(strip_think(content))
    }
}

fn strip_think(s: &str) -> String {
    static THINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<think>.*?</think>").unwrap());
    THINK.replace_all(s, "").trim().to_string()
}

/// Which numbered sentences does the question need? Returns indices only:
/// the model never rewrites text, so it cannot invent or leak anything.
/// On any failure returns all sentences (the user still reviews them).
pub async fn select_sentences(client: &LemonadeClient, question: &str, sentences: &[String]) -> Selection {
    let all = || Selection { indices: (0..sentences.len()).collect(), fallback: true };
    if sentences.is_empty() {
        return all();
    }
    let numbered = sentences.iter().enumerate().map(|(i, s)| format!("{i}: {s}")).collect::<Vec<_>>().join("\n");
    let system = "You choose which numbered sentences of a letter are needed to answer the user's question. \
        Return JSON: {\"sentences\": [numbers]}. Always include sentences with deadlines, amounts, \
        legal references and requested actions. Leave out addresses, greetings and signatures. \
        Return numbers only. Never rewrite text.";
    let schema = json!({
        "type": "object",
        "required": ["sentences"],
        "properties": { "sentences": { "type": "array", "items": { "type": "integer" } } }
    });
    let user = format!("Question: {question}\n\nSentences:\n{numbered}");
    let Ok(reply) = client.chat(system, &user, Some(schema), 120).await else { return all() };

    #[derive(Deserialize)]
    struct Raw {
        sentences: Vec<i64>,
    }
    let Ok(raw) = serde_json::from_str::<Raw>(&reply) else { return all() };
    let mut indices: Vec<usize> = raw
        .sentences
        .into_iter()
        .filter_map(|n| usize::try_from(n).ok())
        .filter(|&n| n < sentences.len())
        .collect();
    indices.sort_unstable();
    indices.dedup();
    if indices.is_empty() {
        return all();
    }
    Selection { indices, fallback: false }
}

#[derive(Clone, Serialize)]
pub struct Selection {
    pub indices: Vec<usize>,
    /// True when the model failed and every sentence was selected instead.
    pub fallback: bool,
}

/// Local-only answer to the user's question. A 1-2B model is good at
/// short, structured answers; long legal writing is left to the bridge.
#[derive(Clone, Serialize, Deserialize)]
pub struct LocalAnswer {
    pub answer: String,
    pub deadline: String,
    pub amount: String,
    pub next_step: String,
}

pub async fn answer(client: &LemonadeClient, question: &str, letter: &str) -> Result<LocalAnswer, LocalError> {
    let system = "You help someone understand an official or rental letter from Germany. \
        Answer the user's question directly, in the same language as the question (English if unsure), in simple words. \
        Use only facts from the letter. Placeholders like [PERSON_1] or [PASSPORT_1] stand for real details: copy them exactly, never invent values. \
        Return JSON with: answer (2-4 sentences that answer the question), deadline (the relevant date, or \"none stated\"), \
        amount (money involved with currency, or \"none stated\"), next_step (one concrete action for the user, 1-2 sentences).";
    let schema = json!({
        "type": "object",
        "required": ["answer", "deadline", "amount", "next_step"],
        "properties": {
            "answer": { "type": "string" },
            "deadline": { "type": "string" },
            "amount": { "type": "string" },
            "next_step": { "type": "string" }
        }
    });
    let letter = cap(letter, 7000);
    let user = format!("Letter:\n{letter}\n\nQuestion: {question}");
    let reply = client.chat(system, &user, Some(schema), 350).await?;
    serde_json::from_str(&reply).map_err(|e| LocalError::BadReply(e.to_string()))
}

/// One personal-data item the local model found that the rules missed.
#[derive(Clone, Serialize, Deserialize)]
pub struct Finding {
    pub text: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// Detection layer 2: the rules already replaced what they found with
/// [PLACEHOLDERS]; the local model lists personal data still visible.
/// The caller must verify every value against the original letter.
pub async fn find_missed(client: &LemonadeClient, redacted_letter: &str) -> Result<Vec<Finding>, LocalError> {
    // Small models copy bracketed placeholders back, so blank them out.
    static PH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[A-Z_]+_\d+\]").unwrap());
    let blanked = PH.replace_all(redacted_letter, "___").into_owned();
    let system = "You find personal data in a German letter. Personal details already removed are shown as ___ ; never return ___.\n\
        Return only items that are still written out in the text:\n\
        - PERSON: names of private people (e.g. \"Jan Weber\", \"Mia\").\n\
        - ID_NUMBER / CASE_NO / PASSPORT / TAX_ID: personal numbers or codes (customer, contract, insurance, ID, passport numbers).\n\
        - ADDRESS, PHONE, EMAIL, IBAN, DATE_OF_BIRTH, BIRTH_PLACE, NATIONALITY.\n\
        Never return: amounts, dates of the letter, deadlines, laws, offices, companies, institutions.\n\
        Example: \"Laut Nachbar Jan Weber ist die Wohnung ab 01.03.2027 frei.\" -> {\"items\":[{\"text\":\"Jan Weber\",\"type\":\"PERSON\"}]}\n\
        If nothing is left: {\"items\":[]}";
    let schema = json!({
        "type": "object",
        "required": ["items"],
        "properties": {
            "items": {
                "type": "array",
                "maxItems": 15,
                "items": {
                    "type": "object",
                    "required": ["text", "type"],
                    "properties": {
                        "text": { "type": "string" },
                        "type": { "type": "string", "enum": [
                            "PERSON", "ADDRESS", "DATE_OF_BIRTH", "BIRTH_PLACE", "NATIONALITY", "PASSPORT",
                            "ID_NUMBER", "TAX_ID", "CASE_NO", "PHONE", "EMAIL", "IBAN"
                        ] }
                    }
                }
            }
        }
    });
    #[derive(Deserialize)]
    struct Raw {
        items: Vec<Finding>,
    }
    let mut all = Vec::new();
    for chunk in chunks(&blanked, 4000).into_iter().take(3) {
        let reply = client.chat(system, &format!("Letter:\n{chunk}"), Some(schema.clone()), 300).await?;
        let raw: Raw = serde_json::from_str(&reply).map_err(|e| LocalError::BadReply(e.to_string()))?;
        all.extend(raw.items.into_iter().filter(|f| !f.text.contains("___") && !f.text.trim().is_empty()));
    }
    Ok(all)
}

fn cap(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Split long text at paragraph breaks into pieces of about `size` chars.
fn chunks(s: &str, size: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for para in s.split("\n\n") {
        if !cur.is_empty() && cur.chars().count() + para.chars().count() > size {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push_str("\n\n");
        }
        cur.push_str(cap(para, size));
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback() {
        assert!(LemonadeClient::new("http://localhost:13305/api/v1", "m").is_ok());
        assert!(LemonadeClient::new("http://127.0.0.1:8000/api/v1", "m").is_ok());
        assert!(LemonadeClient::new("http://[::1]:8000/api/v1", "m").is_ok());
        assert!(LemonadeClient::new("https://api.example.com/v1", "m").is_err());
        assert!(LemonadeClient::new("http://localhost.evil.com/v1", "m").is_err());
        assert!(LemonadeClient::new("http://10.0.0.5/v1", "m").is_err());
    }

    #[test]
    fn strips_thinking() {
        assert_eq!(strip_think("<think>\nhm\n</think>\n{\"a\":1}"), "{\"a\":1}");
    }
}
