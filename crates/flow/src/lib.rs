//! The whole request in one call: read the document, find personal
//! details (rules + local LLM), hide them, answer locally, restore names.
//! Every step is recorded in a [`Trace`] for the "behind the scenes" view.
//!
//! The cloud bridge is never used here: it needs an explicit, separate
//! user action (`prepare_brief` then `send_brief`).

use bridge::CloudConfig;
use local::LemonadeClient;
use pipeline::{extract::Extracted, Entity, Label, Leak, Session};
use serde::Serialize;
use std::time::Instant;

/// Progress shown in the chat while the user waits.
#[derive(Clone, Serialize)]
pub struct Progress {
    pub step: &'static str,
    pub text: String,
}

#[derive(Clone, Serialize)]
pub struct Answer {
    pub answer: String,
    pub deadline: String,
    pub amount: String,
    pub next_step: String,
    /// Placeholder-like tokens the model wrote that match nothing.
    pub unmatched: Vec<String>,
}

/// Everything that happened, for the expandable panel.
#[derive(Clone, Serialize)]
pub struct Trace {
    pub document: Option<DocInfo>,
    pub entities: Vec<Entity>,
    pub rule_count: usize,
    pub llm_count: usize,
    pub llm_check_ok: bool,
    pub detect_seconds: f32,
    /// Exactly what the local model was given (pseudonymised).
    pub model_input: String,
    pub answer_seconds: f32,
    pub total_seconds: f32,
    pub model: String,
    pub left_device: bool,
}

#[derive(Clone, Serialize)]
pub struct DocInfo {
    pub method: String,
    pub pages: usize,
    pub ocr_pages: usize,
    pub ocr_confidence: Option<f32>,
    pub read_seconds: f32,
    pub chars: usize,
    pub reused: bool,
}

#[derive(Clone, Serialize)]
pub struct Turn {
    pub answer: Answer,
    pub trace: Trace,
}

#[derive(Clone, Serialize)]
pub struct Brief {
    pub sentences: Vec<String>,
    pub selected: Vec<usize>,
    pub fallback: bool,
    pub outgoing: String,
    pub original_chars: usize,
    pub seconds: f32,
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CloudResult {
    Reply { text: String, unmatched: Vec<String>, sent_chars: usize },
    Blocked { leaks: Vec<Leak> },
}

struct Doc {
    session: Session,
    info: DocInfo,
    rule_count: usize,
    llm_count: usize,
    llm_check_ok: bool,
    detect_seconds: f32,
}

pub struct Assistant {
    pub lemonade: LemonadeClient,
    pub cloud: Option<CloudConfig>,
    doc: Option<Doc>,
    question: String,
    brief: Option<String>,
}

impl Assistant {
    pub fn new(lemonade: LemonadeClient, cloud: Option<CloudConfig>) -> Self {
        Self { lemonade, cloud, doc: None, question: String::new(), brief: None }
    }

    pub fn has_document(&self) -> bool {
        self.doc.is_some()
    }

    /// One chat turn. With a file, it becomes the current document;
    /// without one, the question is about the document already loaded.
    pub async fn ask(
        &mut self,
        file: Option<(String, Vec<u8>)>,
        question: &str,
        progress: &(dyn Fn(Progress) + Send + Sync),
    ) -> Result<Turn, String> {
        let started = Instant::now();
        let question = question.trim();
        if question.is_empty() {
            return Err("Type a question about your letter.".into());
        }
        self.brief = None;

        if let Some((name, bytes)) = file {
            progress(Progress { step: "read", text: "Reading your document on this device…".into() });
            let ex: Extracted = tokio::task::spawn_blocking(move || pipeline::extract::extract(&name, &bytes))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            if ex.ocr_pages > 0 {
                progress(Progress { step: "read", text: format!("Read {} scanned page(s) with OCR.", ex.ocr_pages) });
            }

            progress(Progress { step: "detect", text: "Finding personal details…".into() });
            let t = Instant::now();
            let mut session = Session::new(&ex.text);
            let rule_count = distinct(session.entities());

            progress(Progress { step: "check", text: "Local AI double-checks for anything missed…".into() });
            let redacted = session.pseudonymise(&ex.text);
            let (llm_count, llm_check_ok) = match local::find_missed(&self.lemonade, &redacted).await {
                Ok(found) => {
                    let mut n = 0;
                    for f in found {
                        if let Some(label) = Label::parse(&f.kind) {
                            if session.add_found(&f.text, label) {
                                n += 1;
                            }
                        }
                    }
                    (n, true)
                }
                Err(e) => {
                    eprintln!("llm check failed: {e}");
                    (0, false)
                }
            };
            eprintln!("detect: {} (rules {}, llm {})", session.summary(), rule_count, llm_count);
            self.doc = Some(Doc {
                info: DocInfo {
                    method: ex.method.clone(),
                    pages: ex.pages,
                    ocr_pages: ex.ocr_pages,
                    ocr_confidence: ex.ocr_confidence,
                    read_seconds: ex.seconds,
                    chars: ex.text.chars().count(),
                    reused: false,
                },
                session,
                rule_count,
                llm_count,
                llm_check_ok,
                detect_seconds: t.elapsed().as_secs_f32(),
            });
        } else if let Some(doc) = self.doc.as_mut() {
            doc.info.reused = true;
        }

        let doc = self.doc.as_mut().ok_or("Attach a letter (PDF, photo or text file) with your question.")?;
        doc.session.absorb_question(question);
        self.question = question.to_string();

        progress(Progress { step: "answer", text: "Writing the answer with the local model…".into() });
        let t = Instant::now();
        let q = doc.session.pseudonymise(question);
        let letter = doc.session.pseudonymise(doc.session.original_text());
        let a = local::answer(&self.lemonade, &q, &letter).await.map_err(|e| {
            format!("The local model did not answer ({e}). Is Lemonade running?")
        })?;
        let mut unmatched = Vec::new();
        let mut restore = |s: &str| {
            let r = doc.session.restore(s);
            unmatched.extend(r.unmatched);
            r.text
        };
        let answer = Answer {
            answer: restore(&a.answer),
            deadline: restore(&a.deadline),
            amount: restore(&a.amount),
            next_step: restore(&a.next_step),
            unmatched: Vec::new(),
        };
        let answer = Answer { unmatched, ..answer };
        let answer_seconds = t.elapsed().as_secs_f32();

        Ok(Turn {
            answer,
            trace: Trace {
                document: Some(doc.info.clone()),
                entities: doc.session.entities().to_vec(),
                rule_count: doc.rule_count,
                llm_count: doc.llm_count,
                llm_check_ok: doc.llm_check_ok,
                detect_seconds: doc.detect_seconds,
                model_input: format!("Letter:\n{letter}\n\nQuestion: {q}"),
                answer_seconds,
                total_seconds: started.elapsed().as_secs_f32(),
                model: self.lemonade.model.clone(),
                left_device: false,
            },
        })
    }

    /// Hide or show one detected item. Returns the updated list and the
    /// redacted letter preview.
    pub fn set_hidden(&mut self, id: usize, hidden: bool) -> Result<(Vec<Entity>, String), String> {
        let doc = self.doc.as_mut().ok_or("no document")?;
        doc.session.set_hidden(id, hidden);
        self.brief = None;
        Ok((doc.session.entities().to_vec(), doc.session.pseudonymise(doc.session.original_text())))
    }

    /// The user hides extra text everywhere in the letter.
    pub fn hide_text(&mut self, text: &str) -> Result<(Vec<Entity>, String), String> {
        let doc = self.doc.as_mut().ok_or("no document")?;
        doc.session.add_custom(text, Label::Custom).ok_or("Type at least two characters to hide.")?;
        self.brief = None;
        Ok((doc.session.entities().to_vec(), doc.session.pseudonymise(doc.session.original_text())))
    }

    /// Optional bridge, step 1: the local model picks the lines the
    /// question needs; the result is shown for approval.
    pub async fn prepare_brief(&mut self) -> Result<Brief, String> {
        let t = Instant::now();
        let doc = self.doc.as_ref().ok_or("no document")?;
        let sentences = doc.session.sentences();
        let q = doc.session.pseudonymise(&self.question);
        let sel = local::select_sentences(&self.lemonade, &q, &sentences).await;
        let lines: Vec<String> = sel.indices.iter().map(|&i| sentences[i].clone()).collect();
        let outgoing = format!("Question: {q}\n\nRelevant lines from the letter:\n{}", lines.join("\n"));
        self.brief = Some(outgoing.clone());
        Ok(Brief {
            selected: sel.indices,
            fallback: sel.fallback,
            original_chars: doc.session.original_text().chars().count(),
            outgoing,
            sentences,
            seconds: t.elapsed().as_secs_f32(),
        })
    }

    /// Optional bridge, step 2: leak check, the single outbound call,
    /// restore. `approved` must equal the brief the user was shown.
    pub async fn send_brief(&mut self, approved: &str) -> Result<CloudResult, String> {
        let cfg = self.cloud.clone().ok_or("Cloud mode is off. Add CLOUD_API_KEY to .env to enable it.")?;
        let doc = self.doc.as_ref().ok_or("no document")?;
        if self.brief.as_deref() != Some(approved) {
            return Err("The brief changed. Prepare it again and review it before sending.".into());
        }
        let brief = match bridge::leak_check(&doc.session, approved) {
            Ok(b) => b,
            Err(leaks) => return Ok(CloudResult::Blocked { leaks }),
        };
        let sent_chars = brief.text().chars().count();
        let reply = bridge::send(&cfg, &brief).await.map_err(|e| e.to_string())?;
        let restored = doc.session.restore(&reply);
        Ok(CloudResult::Reply { text: restored.text, unmatched: restored.unmatched, sent_chars })
    }
}

fn distinct(entities: &[Entity]) -> usize {
    let mut p: Vec<&str> = entities.iter().map(|e| e.placeholder.as_str()).collect();
    p.sort_unstable();
    p.dedup();
    p.len()
}
