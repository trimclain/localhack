// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Privacy Avatar desktop app: a chat over the Rust core.
//!
//! The webview never touches documents or the network. It calls these
//! commands; all processing happens in `flow`. Logs contain counts only.

use bridge::CloudConfig;
use flow::{Assistant, Brief, CloudResult, Progress, Turn};
use local::LemonadeClient;
use pipeline::Entity;
use serde::Serialize;
use std::collections::HashMap;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Mutex;

struct AppState {
    assistant: Mutex<Assistant>,
    lemonade: LemonadeClient,
    cloud_model: Option<String>,
}

type CmdResult<T> = Result<T, String>;

#[derive(Serialize)]
struct AppStatus {
    lemonade: local::Status,
    cloud_configured: bool,
    cloud_model: Option<String>,
    ocr_available: bool,
}

#[tauri::command]
async fn status(state: State<'_, AppState>) -> CmdResult<AppStatus> {
    Ok(AppStatus {
        lemonade: state.lemonade.status().await,
        cloud_configured: state.cloud_model.is_some(),
        cloud_model: state.cloud_model.clone(),
        ocr_available: pipeline::extract::tesseract_path().is_some(),
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One chat turn. The file (if any) arrives as the raw request body; the
/// question and file name as URI-encoded headers.
#[tauri::command]
async fn ask(app: AppHandle, state: State<'_, AppState>, request: tauri::ipc::Request<'_>) -> CmdResult<Turn> {
    let header = |k: &str| request.headers().get(k).and_then(|v| v.to_str().ok()).map(percent_decode);
    let question = header("x-question").unwrap_or_default();
    let file = match (header("x-file-name"), request.body()) {
        (Some(name), tauri::ipc::InvokeBody::Raw(bytes)) if !bytes.is_empty() => Some((name, bytes.clone())),
        _ => None,
    };
    let emit = move |p: Progress| {
        let _ = app.emit("progress", p);
    };
    let mut a = state.assistant.lock().await;
    a.ask(file, &question, &emit).await
}

#[derive(Serialize)]
struct Hidden {
    entities: Vec<Entity>,
    redacted: String,
}

#[tauri::command]
async fn set_hidden(state: State<'_, AppState>, id: usize, hidden: bool) -> CmdResult<Hidden> {
    let (entities, redacted) = state.assistant.lock().await.set_hidden(id, hidden)?;
    Ok(Hidden { entities, redacted })
}

#[tauri::command]
async fn hide_text(state: State<'_, AppState>, text: String) -> CmdResult<Hidden> {
    let (entities, redacted) = state.assistant.lock().await.hide_text(&text)?;
    Ok(Hidden { entities, redacted })
}

#[tauri::command]
async fn prepare_brief(state: State<'_, AppState>) -> CmdResult<Brief> {
    state.assistant.lock().await.prepare_brief().await
}

#[tauri::command]
async fn send_brief(state: State<'_, AppState>, approved: String) -> CmdResult<CloudResult> {
    state.assistant.lock().await.send_brief(&approved).await
}

/// Read KEY=VALUE lines from .env (working directory or its parent).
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
    let cloud_model = cloud.as_ref().map(|c| c.model.clone());
    eprintln!("Privacy Avatar: local model {}, cloud {}", lemonade.model, if cloud.is_some() { "on" } else { "off" });

    let state = AppState {
        assistant: Mutex::new(Assistant::new(lemonade.clone(), cloud)),
        lemonade: lemonade.clone(),
        cloud_model,
    };
    tauri::Builder::default()
        .manage(state)
        .setup(move |_| {
            // Load the model in the background so the first question is faster.
            let l = lemonade.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = l.load().await {
                    eprintln!("model preload failed: {e}");
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![status, ask, set_hidden, hide_text, prepare_brief, send_brief])
        .run(tauri::generate_context!())
        .expect("error while running Privacy Avatar");
}
