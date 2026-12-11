// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Privacy Avatar desktop app: Tauri commands over the Rust core.
//!
//! The webview never touches documents or the network. It calls these
//! commands; all processing happens here. Logs contain counts only.

use bridge::CloudConfig;
use local::LemonadeClient;
use pipeline::{Entity, Label, Leak, Session};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::State;

struct AppState {
    inner: Mutex<Inner>,
    lemonade: LemonadeClient,
    cloud: Option<CloudConfig>,
}

#[derive(Default)]
struct Inner {
    session: Option<Session>,
    question: String,
    selected: Vec<usize>,
    selection_note: String,
    /// Exactly what the user sees in the review gate and what Send sends.
    outgoing: String,
}

/// Everything the review screen shows.
#[derive(Serialize)]
struct View {
    original: String,
    entities: Vec<Entity>,
    sentences: Vec<String>,
    selected: Vec<usize>,
    selection_note: String,
    question_out: String,
    outgoing: String,
    original_chars: usize,
    outgoing_chars: usize,
}

type CmdResult<T> = Result<T, String>;

fn build_outgoing(session: &Session, question: &str, selected: &[usize]) -> (String, Vec<String>, String) {
    let sentences = session.sentences();
    let q = session.pseudonymise(question.trim());
    let lines: Vec<String> = selected
        .iter()
        .filter(|&&i| i < sentences.len())
        .map(|&i| sentences[i].clone())
        .collect();
    let outgoing = if lines.is_empty() {
        format!("Question: {q}")
    } else {
        format!("Question: {q}\n\nRelevant lines from the letter:\n{}", lines.join("\n"))
    };
    (outgoing, sentences, q)
}

fn view(inner: &mut Inner) -> CmdResult<View> {
    let session = inner.session.as_ref().ok_or("no document loaded")?;
    let (outgoing, sentences, question_out) = build_outgoing(session, &inner.question, &inner.selected);
    inner.selected.retain(|&i| i < sentences.len());
    inner.outgoing = outgoing.clone();
    Ok(View {
        original: session.original_text().to_string(),
        entities: session.entities().to_vec(),
        selected: inner.selected.clone(),
        selection_note: inner.selection_note.clone(),
        question_out,
        original_chars: session.original_text().chars().count(),
        outgoing_chars: outgoing.chars().count(),
        outgoing,
        sentences,
    })
}

#[derive(Serialize)]
struct AppStatus {
    lemonade: local::Status,
    cloud_configured: bool,
    cloud_model: Option<String>,
}

#[tauri::command]
async fn status(state: State<'_, AppState>) -> CmdResult<AppStatus> {
    Ok(AppStatus {
        lemonade: state.lemonade.status().await,
        cloud_configured: state.cloud.is_some(),
        cloud_model: state.cloud.as_ref().map(|c| c.model.clone()),
    })
}

#[tauri::command]
async fn load_model(state: State<'_, AppState>) -> CmdResult<()> {
    state.lemonade.load().await.map_err(|e| e.to_string())
}

#[tauri::command]
fn extract_file(name: String, bytes: Vec<u8>) -> CmdResult<String> {
    pipeline::extract::extract(&name, &bytes).map_err(|e| e.to_string())
}

#[tauri::command]
fn analyze(state: State<'_, AppState>, text: String, question: String) -> CmdResult<View> {
    let text = pipeline::extract::normalise(&text);
    if text.trim().is_empty() {
        return Err("the letter is empty".into());
    }
    let mut session = Session::new(&text);
    session.absorb_question(&question);
    eprintln!("analyze: {}", session.summary());
    let n = session.sentences().len();
    let mut inner = state.inner.lock().unwrap();
    *inner = Inner {
        session: Some(session),
        question,
        // Until the local model has chosen, everything is selected.
        selected: (0..n).collect(),
        selection_note: "All lines selected. Ask the local AI to pick only the lines your question needs.".into(),
        outgoing: String::new(),
    };
    view(&mut inner)
}

#[tauri::command]
fn set_question(state: State<'_, AppState>, question: String) -> CmdResult<View> {
    let mut inner = state.inner.lock().unwrap();
    if let Some(s) = inner.session.as_mut() {
        s.absorb_question(&question);
    }
    inner.question = question;
    view(&mut inner)
}

#[tauri::command]
fn set_hidden(state: State<'_, AppState>, id: usize, hidden: bool) -> CmdResult<View> {
    let mut inner = state.inner.lock().unwrap();
    inner.session.as_mut().ok_or("no document loaded")?.set_hidden(id, hidden);
    view(&mut inner)
}

#[tauri::command]
fn add_custom(state: State<'_, AppState>, text: String) -> CmdResult<View> {
    let mut inner = state.inner.lock().unwrap();
    let session = inner.session.as_mut().ok_or("no document loaded")?;
    session.add_custom(&text, Label::Custom).ok_or("select at least two characters to hide")?;
    view(&mut inner)
}

#[tauri::command]
fn set_selected(state: State<'_, AppState>, indices: Vec<usize>) -> CmdResult<View> {
    let mut inner = state.inner.lock().unwrap();
    let mut indices = indices;
    indices.sort_unstable();
    indices.dedup();
    inner.selected = indices;
    inner.selection_note = "Lines edited by you.".into();
    view(&mut inner)
}

/// Core local-AI step: Lemonade picks the sentence numbers the question needs.
#[tauri::command]
async fn select_sentences(state: State<'_, AppState>) -> CmdResult<View> {
    let (q, sentences) = {
        let inner = state.inner.lock().unwrap();
        let s = inner.session.as_ref().ok_or("no document loaded")?;
        if inner.question.trim().is_empty() {
            return Err("type a question first".into());
        }
        (s.pseudonymise(&inner.question), s.sentences())
    };
    let started = std::time::Instant::now();
    let sel = local::select_sentences(&state.lemonade, &q, &sentences).await;
    eprintln!("select: {} of {} lines, fallback={}, {:.1}s", sel.indices.len(), sentences.len(), sel.fallback, started.elapsed().as_secs_f32());
    let mut inner = state.inner.lock().unwrap();
    inner.selection_note = if sel.fallback {
        "The local model could not choose, so all lines stay selected. Untick what you don't want to send.".into()
    } else {
        format!(
            "Local AI picked {} of {} lines in {:.0} s. Check them and tick or untick as needed.",
            sel.indices.len(),
            sentences.len(),
            started.elapsed().as_secs_f32()
        )
    };
    inner.selected = sel.indices;
    view(&mut inner)
}

#[derive(Serialize)]
struct LocalReply {
    summary: String,
    deadline: String,
    amount: String,
    next_step: String,
    unmatched: Vec<String>,
    seconds: f32,
}

/// Local-only mode: nothing leaves the machine.
#[tauri::command]
async fn answer_local(state: State<'_, AppState>) -> CmdResult<LocalReply> {
    let (q, excerpt) = {
        let inner = state.inner.lock().unwrap();
        let s = inner.session.as_ref().ok_or("no document loaded")?;
        let (_, sentences, q) = build_outgoing(s, &inner.question, &inner.selected);
        let lines: Vec<String> = inner.selected.iter().filter_map(|&i| sentences.get(i).cloned()).collect();
        (q, lines.join("\n"))
    };
    if q.trim().is_empty() {
        return Err("type a question first".into());
    }
    let started = std::time::Instant::now();
    let a = local::answer(&state.lemonade, &q, &excerpt).await.map_err(|e| e.to_string())?;
    let inner = state.inner.lock().unwrap();
    let s = inner.session.as_ref().ok_or("no document loaded")?;
    let mut unmatched = Vec::new();
    let mut r = |t: &str| {
        let res = s.restore(t);
        unmatched.extend(res.unmatched);
        res.text
    };
    Ok(LocalReply {
        summary: r(&a.summary),
        deadline: r(&a.deadline),
        amount: r(&a.amount),
        next_step: r(&a.next_step),
        unmatched,
        seconds: started.elapsed().as_secs_f32(),
    })
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum CloudResult {
    Reply { text: String, unmatched: Vec<String>, sent_chars: usize },
    Blocked { leaks: Vec<Leak> },
}

/// Bridge mode: leak check, then the single outbound call, then restore.
#[tauri::command]
async fn send_cloud(state: State<'_, AppState>, approved: String) -> CmdResult<CloudResult> {
    let cfg = state.cloud.clone().ok_or("bridge mode is off: set CLOUD_API_KEY in .env to enable it")?;
    let brief = {
        let inner = state.inner.lock().unwrap();
        let s = inner.session.as_ref().ok_or("no document loaded")?;
        // Send only what the user approved, and only if it is still current.
        if approved != inner.outgoing {
            return Err("the outgoing text changed: review it again before sending".into());
        }
        match bridge::leak_check(s, &inner.outgoing) {
            Ok(b) => b,
            Err(leaks) => {
                eprintln!("send blocked: {} leak(s)", leaks.len());
                return Ok(CloudResult::Blocked { leaks });
            }
        }
    };
    let sent_chars = brief.text().chars().count();
    let reply = bridge::send(&cfg, &brief).await.map_err(|e| e.to_string())?;
    let inner = state.inner.lock().unwrap();
    let s = inner.session.as_ref().ok_or("no document loaded")?;
    let restored = s.restore(&reply);
    Ok(CloudResult::Reply { text: restored.text, unmatched: restored.unmatched, sent_chars })
}

/// Read KEY=VALUE lines from .env next to the working directory, if present.
/// Real environment variables win.
fn load_env() -> HashMap<String, String> {
    let mut vars = HashMap::new();
    for path in [".env", "../.env"] {
        if let Ok(text) = std::fs::read_to_string(path) {
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    vars.entry(k.trim().to_string()).or_insert_with(|| v.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    for (k, v) in std::env::vars() {
        vars.insert(k, v);
    }
    vars
}

fn main() {
    let env = load_env();
    let get = |k: &str, d: &str| env.get(k).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| d.to_string());
    let lemonade = LemonadeClient::new(
        &get("LEMONADE_BASE_URL", "http://localhost:13305/api/v1"),
        &get("LOCAL_MODEL", "Qwen3-1.7B-GGUF"),
    )
    .expect("LEMONADE_BASE_URL must be a loopback http:// address");
    let cloud = CloudConfig::new(
        &get("CLOUD_BASE_URL", "https://api.openai.com/v1"),
        &get("CLOUD_MODEL", "gpt-4o-mini"),
        &get("CLOUD_API_KEY", ""),
    );
    eprintln!("Privacy Avatar: local model {}, bridge {}", lemonade.model, if cloud.is_some() { "on" } else { "off" });

    tauri::Builder::default()
        .manage(AppState { inner: Mutex::new(Inner::default()), lemonade, cloud })
        .invoke_handler(tauri::generate_handler![
            status,
            load_model,
            extract_file,
            analyze,
            set_question,
            set_hidden,
            add_custom,
            set_selected,
            select_sentences,
            answer_local,
            send_cloud
        ])
        .run(tauri::generate_context!())
        .expect("error while running Privacy Avatar");
}
