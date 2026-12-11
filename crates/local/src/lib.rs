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

/// Short, structured local-only answer. A 1-2B model is good at extracting
/// these fields; long legal writing is left to the optional bridge.
#[derive(Clone, Serialize, Deserialize)]
pub struct LocalAnswer {
    pub summary: String,
    pub deadline: String,
    pub amount: String,
    pub next_step: String,
}

pub async fn answer(client: &LemonadeClient, question: &str, excerpt: &str) -> Result<LocalAnswer, LocalError> {
    let system = "You help someone understand a German letter. Answer in simple English. \
        Use only the letter excerpt. Placeholders like [PERSON_1] stand for real names: copy them exactly. \
        Return JSON with: summary (what the letter wants, max 2 sentences), deadline (date or \"none stated\"), \
        amount (with currency or \"none stated\"), next_step (one concrete action, max 2 sentences).";
    let schema = json!({
        "type": "object",
        "required": ["summary", "deadline", "amount", "next_step"],
        "properties": {
            "summary": { "type": "string" },
            "deadline": { "type": "string" },
            "amount": { "type": "string" },
            "next_step": { "type": "string" }
        }
    });
    let user = format!("Question: {question}\n\nLetter excerpt:\n{excerpt}");
    let reply = client.chat(system, &user, Some(schema), 300).await?;
    serde_json::from_str(&reply).map_err(|e| LocalError::BadReply(e.to_string()))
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
