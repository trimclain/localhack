//! The bridge: the ONLY code that talks to an external AI.
//!
//! `send()` accepts a [`CheckedBrief`], and the only way to get one is
//! [`leak_check`]. So nothing reaches the network without passing the
//! leak check first: the type system enforces the safety rule.

use pipeline::{Leak, Session};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone)]
pub struct CloudConfig {
    pub base_url: String,
    pub model: String,
    api_key: String,
}

impl CloudConfig {
    /// None when no API key is set: the app runs local-only.
    pub fn new(base_url: &str, model: &str, api_key: &str) -> Option<Self> {
        let api_key = api_key.trim();
        if api_key.is_empty() || base_url.trim().is_empty() || !base_url.starts_with("https://") {
            return None;
        }
        Some(Self { base_url: base_url.trim_end_matches('/').into(), model: model.into(), api_key: api_key.into() })
    }
}

/// Outgoing text that passed the leak check. Cannot be built any other way.
pub struct CheckedBrief(String);

impl CheckedBrief {
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// Re-scan the exact outgoing text for every original value. Any hit blocks.
pub fn leak_check(session: &Session, outgoing: &str) -> Result<CheckedBrief, Vec<Leak>> {
    let leaks = session.find_leaks(outgoing);
    if leaks.is_empty() {
        Ok(CheckedBrief(outgoing.to_string()))
    } else {
        Err(leaks)
    }
}

pub const SYSTEM_PROMPT: &str = "You help an international resident in Germany understand an official or rental letter. \
Personal details were replaced by placeholders like [PERSON_1] or [IBAN_1]. Copy placeholders exactly as written: \
do not translate, change or fill them in. Do not include links or images. \
Reply in two parts: 1) EXPLANATION: what the letter means and what to do, in simple English. \
2) DRAFT REPLY: a short, polite reply letter in German the user can send.";

#[derive(Debug)]
pub struct SendError(pub String);

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cloud request failed: {}", self.0)
    }
}

impl std::error::Error for SendError {}

/// The single outbound call. Sends only the approved, leak-checked brief:
/// no file names, metadata or images.
pub async fn send(cfg: &CloudConfig, brief: &CheckedBrief) -> Result<String, SendError> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| SendError(e.to_string()))?;
    let body = json!({
        "model": cfg.model,
        "temperature": 0.2,
        "messages": [
            { "role": "system", "content": SYSTEM_PROMPT },
            { "role": "user", "content": brief.text() }
        ]
    });
    let resp: Value = http
        .post(format!("{}/chat/completions", cfg.base_url))
        .bearer_auth(&cfg.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| SendError(e.to_string()))?
        .error_for_status()
        .map_err(|e| SendError(e.to_string()))?
        .json()
        .await
        .map_err(|e| SendError(e.to_string()))?;
    resp["choices"][0]["message"]["content"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| SendError("no content in reply".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_leaks_and_passes_clean_text() {
        let s = Session::new("Sehr geehrte Frau Anna Schmidt,\nIBAN: DE89 3704 0044 0532 0130 00");
        assert!(leak_check(&s, "Write to Anna Schmidt").is_err());
        assert!(leak_check(&s, "IBAN DE8937040044 0532013000").is_err());
        let ok = leak_check(&s, "Write to [PERSON_1] about [IBAN_1]").unwrap();
        assert_eq!(ok.text(), "Write to [PERSON_1] about [IBAN_1]");
    }

    #[test]
    fn no_key_means_local_only() {
        assert!(CloudConfig::new("https://api.example.com/v1", "m", "").is_none());
        assert!(CloudConfig::new("http://api.example.com/v1", "m", "k").is_none());
        assert!(CloudConfig::new("https://api.example.com/v1", "m", "k").is_some());
    }
}
