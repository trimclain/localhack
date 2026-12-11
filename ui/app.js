// Privacy Avatar UI. Talks only to the Rust core through Tauri commands.
// All document text is rendered with textContent: no HTML, links or images
// from letters or model replies are ever interpreted.
"use strict";

const invoke = window.__TAURI__?.core?.invoke;
const $ = (id) => document.getElementById(id);
let view = null;
let status = null;

function el(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined) n.textContent = text;
  return n;
}

function showError(id, err) {
  const box = $(id);
  if (!err) { box.hidden = true; return; }
  box.textContent = String(err);
  box.hidden = false;
}

async function call(cmd, args, button) {
  if (!invoke) throw new Error("Run this page inside the Privacy Avatar app (cargo run -p privacy-avatar).");
  if (button) { button.disabled = true; button.classList.add("busy"); }
  try {
    return await invoke(cmd, args || {});
  } finally {
    if (button) { button.disabled = false; button.classList.remove("busy"); }
  }
}

// ---------- status chips ----------
async function refreshStatus() {
  try {
    status = await call("status");
  } catch (e) {
    $("chip-local").textContent = "Local model: unavailable";
    return;
  }
  const l = status.lemonade;
  const chip = $("chip-local");
  if (!l.reachable) {
    chip.textContent = "Lemonade not running";
    chip.className = "chip warn";
  } else if (l.model_loaded === l.model) {
    chip.textContent = `Local model: ${l.model} · ready`;
    chip.className = "chip ok";
  } else {
    chip.textContent = `Local model: ${l.model} · loads on first use`;
    chip.className = "chip";
  }
  const c = $("chip-cloud");
  if (status.cloud_configured) {
    c.textContent = `Bridge: on (${status.cloud_model})`;
    c.className = "chip";
  } else {
    c.textContent = "Bridge: off · local only";
    c.className = "chip off";
  }
  $("btn-cloud").disabled = !status.cloud_configured;
  if (!status.cloud_configured) {
    $("cloud-note").textContent = "Bridge mode is off. Set CLOUD_API_KEY in .env to compare with a cloud model. Local-only works without it.";
  }
}

// ---------- step 1 ----------
$("btn-example").addEventListener("click", () => {
  $("letter").value = window.EXAMPLE_LETTER;
  $("question").value = window.EXAMPLE_QUESTION;
});

$("file").addEventListener("change", async (ev) => {
  const f = ev.target.files[0];
  ev.target.value = "";
  if (!f) return;
  showError("err-input", null);
  try {
    const bytes = Array.from(new Uint8Array(await f.arrayBuffer()));
    $("letter").value = await call("extract_file", { name: f.name, bytes });
  } catch (e) {
    showError("err-input", e);
  }
});

$("btn-analyze").addEventListener("click", async (ev) => {
  showError("err-input", null);
  try {
    render(await call("analyze", { text: $("letter").value, question: $("question").value }, ev.currentTarget));
    $("step-review").hidden = false;
    $("step-answer").hidden = false;
    $("answer-local").hidden = true;
    $("answer-cloud").hidden = true;
    $("step-review").scrollIntoView({ behavior: "smooth", block: "start" });
  } catch (e) {
    showError("err-input", e);
  }
});

let questionTimer = null;
$("question").addEventListener("input", () => {
  if (!view) return;
  clearTimeout(questionTimer);
  questionTimer = setTimeout(async () => {
    try { render(await call("set_question", { question: $("question").value })); } catch (e) { showError("err-input", e); }
  }, 300);
});

// ---------- step 2 ----------
function render(v) {
  view = v;
  renderOriginal();
  renderEntities();
  renderSentences();
  $("selection-note").textContent = v.selection_note;
  $("outgoing").textContent = v.outgoing;
  const pct = Math.round((100 * v.outgoing_chars) / Math.max(1, v.original_chars));
  $("outgoing-size").textContent = `${v.outgoing_chars} characters · ${pct}% of the letter's size`;
  const hidden = new Set(v.entities.filter((e) => e.hidden).map((e) => e.placeholder)).size;
  const unsure = v.entities.filter((e) => e.uncertain).length;
  $("found-summary").textContent =
    `${hidden} personal details hidden` + (unsure ? ` · ${unsure} marked “check me”` : "");
}

function renderOriginal() {
  const box = $("original");
  box.replaceChildren();
  const text = view.original;
  const spans = view.entities.filter((e) => e.end > e.start).sort((a, b) => a.start - b.start);
  // Entity offsets are UTF-8 byte offsets: convert via an encoder.
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const bytes = enc.encode(text);
  let pos = 0;
  for (const e of spans) {
    if (e.start < pos) continue;
    box.append(document.createTextNode(dec.decode(bytes.slice(pos, e.start))));
    const cls = e.hidden ? (e.uncertain ? "mark hidden-mark uncertain-mark" : "mark hidden-mark") : "mark shown-mark";
    const m = el("span", cls, dec.decode(bytes.slice(e.start, e.end)));
    m.title = `${e.label} → ${e.placeholder}` + (e.uncertain ? " (uncertain: please check)" : "") +
      (e.hidden ? "\nClick to show this to the AI" : "\nClick to hide again");
    m.addEventListener("click", () => toggle(e));
    box.append(m);
    pos = e.end;
  }
  box.append(document.createTextNode(dec.decode(bytes.slice(pos))));
}

function renderEntities() {
  const list = $("entity-list");
  list.replaceChildren();
  const seen = new Map();
  for (const e of view.entities) {
    const prev = seen.get(e.placeholder);
    if (prev) { if (e.text.length > prev.text.length) prev.text = e.text; prev.uncertain ||= e.uncertain; continue; }
    seen.set(e.placeholder, { ...e });
  }
  for (const e of seen.values()) {
    const item = el("label", "entity" + (e.hidden ? "" : " shown") + (e.uncertain ? " uncertain" : ""));
    const cb = el("input");
    cb.type = "checkbox";
    cb.checked = e.hidden;
    cb.title = "Hidden from the AI";
    cb.addEventListener("change", () => toggle(e));
    item.append(cb, el("span", "ph", e.placeholder), el("span", "", e.text));
    if (e.source === "question") item.append(el("span", "tag", "from question"));
    list.append(item);
  }
}

function renderSentences() {
  const list = $("sentences");
  list.replaceChildren();
  const selected = new Set(view.selected);
  view.sentences.forEach((s, i) => {
    const on = selected.has(i);
    const li = el("li", on ? "on" : "off");
    const cb = el("input");
    cb.type = "checkbox";
    cb.checked = on;
    cb.addEventListener("change", () => setSelected(i, cb.checked));
    const text = el("span");
    for (const part of s.split(/(\[[A-Z_]+_\d+\])/)) {
      text.append(/^\[[A-Z_]+_\d+\]$/.test(part) ? el("span", "ph-inline", part) : document.createTextNode(part));
    }
    li.append(cb, el("span", "num", String(i)), text);
    list.append(li);
  });
}

async function toggle(e) {
  try { render(await call("set_hidden", { id: e.id, hidden: !e.hidden })); } catch (err) { showError("err-answer", err); }
}

async function setSelected(i, on) {
  const s = new Set(view.selected);
  on ? s.add(i) : s.delete(i);
  try { render(await call("set_selected", { indices: [...s] })); } catch (err) { showError("err-answer", err); }
}

async function hideText(text) {
  if (!text || !text.trim()) return;
  try { render(await call("add_custom", { text: text.trim() })); } catch (err) { showError("err-answer", err); }
}

$("btn-hide-selection").addEventListener("click", () => hideText(window.getSelection().toString()));
$("btn-hide-custom").addEventListener("click", async () => { await hideText($("custom-text").value); $("custom-text").value = ""; });
$("custom-text").addEventListener("keydown", (ev) => { if (ev.key === "Enter") $("btn-hide-custom").click(); });

$("btn-select").addEventListener("click", async (ev) => {
  showError("err-answer", null);
  $("selection-note").textContent = "The local model is reading the numbered lines… (the first call also loads the model)";
  try {
    render(await call("select_sentences", {}, ev.currentTarget));
  } catch (e) {
    $("selection-note").textContent = view.selection_note;
    showError("err-answer", e);
  }
  refreshStatus();
});

// ---------- step 3 ----------
$("btn-local").addEventListener("click", async (ev) => {
  showError("err-answer", null);
  $("answer-local").hidden = true;
  try {
    const a = await call("answer_local", {}, ev.currentTarget);
    $("a-summary").textContent = a.summary;
    $("a-deadline").textContent = a.deadline;
    $("a-amount").textContent = a.amount;
    $("a-next").textContent = a.next_step;
    $("a-meta").textContent = `Answered by ${status?.lemonade?.model ?? "the local model"} in ${a.seconds.toFixed(0)} s.` +
      (a.unmatched.length ? ` Unknown placeholders left as-is: ${a.unmatched.join(", ")}` : "");
    $("answer-local").hidden = false;
  } catch (e) {
    showError("err-answer", e);
  }
  refreshStatus();
});

$("btn-cloud").addEventListener("click", async (ev) => {
  showError("err-answer", null);
  $("answer-cloud").hidden = true;
  try {
    const r = await call("send_cloud", { approved: view.outgoing }, ev.currentTarget);
    if (r.kind === "blocked") {
      showError("err-answer", `Blocked by the leak check: ${r.leaks.map((l) => `${l.label} (${l.placeholder})`).join(", ")} still appear in the outgoing text. Nothing was sent. Hide them and try again.`);
      return;
    }
    $("c-text").textContent = r.text;
    $("c-meta").textContent = `Sent ${r.sent_chars} characters.` +
      (r.unmatched.length ? ` Placeholders the cloud model changed and could not be restored: ${r.unmatched.join(", ")}` : "");
    $("answer-cloud").hidden = false;
  } catch (e) {
    showError("err-answer", e);
  }
});

refreshStatus();
setInterval(refreshStatus, 15000);
