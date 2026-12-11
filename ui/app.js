// Privacy Avatar chat UI. Talks only to the Rust core through Tauri
// commands. Document text and model replies are always rendered with
// textContent: no HTML, links or images from them are ever interpreted.
"use strict";

const tauri = window.__TAURI__;
const invoke = tauri?.core?.invoke;
const $ = (id) => document.getElementById(id);

let pendingFile = null;   // { name, bytes: Uint8Array }
let currentDoc = null;    // name of the document already loaded
let busy = false;
let status = null;
let progressTarget = null;

function el(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined && text !== null) n.textContent = text;
  return n;
}

function svg(path) {
  const ns = "http://www.w3.org/2000/svg";
  const s = document.createElementNS(ns, "svg");
  s.setAttribute("viewBox", "0 0 24 24");
  const p = document.createElementNS(ns, "path");
  p.setAttribute("d", path);
  s.append(p);
  return s;
}
const ICON_DOC = "M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z M14 3v5h5";
const ICON_LOCK = "M6 11h12v9H6z M8.5 11V8a3.5 3.5 0 0 1 7 0v3";

function scrollDown() {
  const c = $("chat");
  c.scrollTop = c.scrollHeight;
}

// ---------------------------------------------------------------- status --
async function refreshStatus() {
  if (!invoke) {
    $("status").textContent = "Open this inside the Privacy Avatar app";
    $("status").className = "status bad";
    return;
  }
  try {
    status = await invoke("status");
  } catch {
    return;
  }
  const l = status.lemonade;
  const s = $("status");
  const model = l.model.replace(/-GGUF$/i, "");
  if (!l.reachable) {
    s.textContent = "Local AI offline: start Lemonade";
    s.className = "status bad";
  } else if (l.model_loaded === l.model) {
    s.textContent = `Local AI ready · ${model}`;
    s.className = "status ok";
  } else {
    s.textContent = `Local AI loading · ${model}`;
    s.className = "status";
  }
}

// -------------------------------------------------------------- composer --
function updateComposer() {
  const q = $("question").value.trim();
  $("send").disabled = busy || !q || (!pendingFile && !currentDoc);
  const box = $("attachments");
  box.replaceChildren();
  if (pendingFile) {
    const chip = el("span", "attach-chip");
    chip.append(svg(ICON_DOC), el("span", "", pendingFile.name));
    const x = el("button", "", "×");
    x.type = "button";
    x.title = "Remove";
    x.addEventListener("click", () => { pendingFile = null; updateComposer(); });
    chip.append(x);
    box.append(chip);
  } else if (currentDoc) {
    const chip = el("span", "attach-chip current");
    chip.append(svg(ICON_DOC), el("span", "", `Asking about ${currentDoc}`));
    box.append(chip);
  }
  box.hidden = !pendingFile && !currentDoc;
  $("question").placeholder = pendingFile || currentDoc ? "Ask about your letter…" : "Attach a letter, then ask your question…";
}

async function attach(file) {
  if (!file) return;
  pendingFile = { name: file.name, bytes: new Uint8Array(await file.arrayBuffer()) };
  updateComposer();
  $("question").focus();
}

$("file").addEventListener("change", (ev) => {
  attach(ev.target.files[0]);
  ev.target.value = "";
});

const q = $("question");
q.addEventListener("input", () => {
  q.style.height = "auto";
  q.style.height = Math.min(q.scrollHeight, 160) + "px";
  updateComposer();
});
q.addEventListener("keydown", (ev) => {
  if (ev.key === "Enter" && !ev.shiftKey) {
    ev.preventDefault();
    if (!$("send").disabled) send();
  }
});
$("send").addEventListener("click", send);

// Drag and drop a letter anywhere.
let dragDepth = 0;
window.addEventListener("dragenter", (e) => { e.preventDefault(); dragDepth++; $("drop-hint").hidden = false; });
window.addEventListener("dragleave", () => { if (--dragDepth <= 0) { dragDepth = 0; $("drop-hint").hidden = true; } });
window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", (e) => {
  e.preventDefault();
  dragDepth = 0;
  $("drop-hint").hidden = true;
  attach(e.dataTransfer.files[0]);
});

document.querySelectorAll(".suggestion").forEach((b) =>
  b.addEventListener("click", () => {
    pendingFile = { name: "example-letter.txt", bytes: new TextEncoder().encode(window.EXAMPLE_LETTER) };
    q.value = b.dataset.q;
    updateComposer();
    send();
  })
);

// ------------------------------------------------------------ messages --
function addUserMessage(text, fileName) {
  $("welcome")?.remove();
  const m = el("div", "msg user");
  const b = el("div", "bubble");
  if (fileName) {
    const chip = el("div", "file-chip");
    chip.append(svg(ICON_DOC), el("span", "", fileName));
    b.append(chip);
  }
  b.append(el("span", "text", text));
  m.append(b);
  $("chat").append(m);
  scrollDown();
}

const STEP_TEXT = {
  read: "Reading your document on this device",
  detect: "Finding personal details",
  check: "Local AI double-checks for anything missed",
  answer: "Writing the answer with the local model",
};

function addPendingAssistant(withFile) {
  const m = el("div", "msg assistant");
  const b = el("div", "bubble");
  const steps = el("ul", "steps");
  const order = withFile ? ["read", "detect", "check", "answer"] : ["answer"];
  const items = {};
  for (const k of order) {
    const li = el("li", "", STEP_TEXT[k]);
    items[k] = li;
    steps.append(li);
  }
  items[order[0]].className = "active";
  const elapsed = el("div", "elapsed", "");
  const t0 = Date.now();
  const timer = setInterval(() => { elapsed.textContent = `${Math.round((Date.now() - t0) / 1000)} s · everything runs on this laptop`; }, 1000);
  b.append(steps, elapsed);
  m.append(b);
  $("chat").append(m);
  scrollDown();
  progressTarget = {
    update(p) {
      const idx = order.indexOf(p.step);
      if (idx < 0) return;
      order.forEach((k, i) => { items[k].className = i < idx ? "done" : i === idx ? "active" : ""; });
      if (p.step === "read" && p.text.includes("OCR")) items.read.textContent = p.text.replace(/\.$/, "");
    },
    bubble: b,
    stop() { clearInterval(timer); },
  };
  return progressTarget;
}

async function send() {
  const question = q.value.trim();
  if (!question || busy) return;
  if (!pendingFile && !currentDoc) return;
  busy = true;
  const file = pendingFile;
  pendingFile = null;
  q.value = "";
  q.style.height = "auto";
  updateComposer();

  addUserMessage(question, file?.name);
  const pending = addPendingAssistant(!!file);
  let answered = null;
  try {
    if (!invoke) throw new Error("Open this inside the Privacy Avatar app.");
    const headers = { "x-question": encodeURIComponent(question) };
    if (file) headers["x-file-name"] = encodeURIComponent(file.name);
    const body = file ? file.bytes : new Uint8Array(0);
    const turn = await invoke("ask", body, { headers });
    if (file) currentDoc = file.name;
    renderAnswer(pending.bubble, turn);
    answered = pending.bubble;
  } catch (e) {
    pending.bubble.replaceChildren(el("p", "error-text", String(e)));
  } finally {
    pending.stop();
    progressTarget = null;
    busy = false;
    updateComposer();
    if (answered) answered.parentElement.previousElementSibling?.scrollIntoView({ block: "start", behavior: "smooth" });
    else scrollDown();
    refreshStatus();
  }
}

// --------------------------------------------------------------- answer --
const none = (s) => !s || /^(none|none stated|n\/a|keine|nicht angegeben|-)$/i.test(s.trim());

function renderAnswer(b, turn) {
  const a = turn.answer;
  const t = turn.trace;
  b.replaceChildren();
  b.append(el("p", "answer-text", a.answer));

  const facts = el("div", "facts");
  if (!none(a.deadline)) { const f = el("div", "fact"); f.append(el("b", "", "Deadline"), document.createTextNode(a.deadline)); facts.append(f); }
  if (!none(a.amount)) { const f = el("div", "fact"); f.append(el("b", "", "Amount"), document.createTextNode(a.amount)); facts.append(f); }
  if (facts.childElementCount) b.append(facts);
  if (!none(a.next_step)) {
    const n = el("p", "next");
    n.append(el("b", "", "What to do next: "), document.createTextNode(a.next_step));
    b.append(n);
  }

  const badge = el("span", "badge");
  badge.append(svg(ICON_LOCK), document.createTextNode("Answered on this laptop · nothing left your device"));
  b.append(badge);
  b.append(renderScenes(turn));
}

function placeholderCount(entities) {
  return new Set(entities.filter((e) => e.hidden).map((e) => e.placeholder)).size;
}

function renderScenes(turn) {
  const t = turn.trace;
  const d = el("details", "scenes");
  const hidden = placeholderCount(t.entities);
  const how = t.document?.ocr_pages ? "read with OCR" : "read from text";
  const summary = el("summary", "", `Behind the scenes · ${hidden} personal detail${hidden === 1 ? "" : "s"} hidden · ${how} · ${Math.round(t.total_seconds)} s`);
  d.append(summary);

  // 1. What happened
  const s1 = el("div", "scene");
  s1.append(el("h4", "", "What happened"));
  const tl = el("ol", "timeline");
  const doc = t.document;
  if (doc && !doc.reused) {
    const method = {
      text: "Read the text file",
      pdf_text: "Read the PDF's text",
      ocr: `Read ${doc.ocr_pages} scanned page${doc.ocr_pages === 1 ? "" : "s"} with OCR (Tesseract)`,
      "pdf_text+ocr": `Read the PDF's text, and ${doc.ocr_pages} scanned page${doc.ocr_pages === 1 ? "" : "s"} with OCR`,
    }[doc.method] || "Read the document";
    const li = el("li", "", method);
    const sub = [`${doc.pages} page${doc.pages === 1 ? "" : "s"}`, `${doc.chars} characters`, `${doc.read_seconds.toFixed(1)} s`];
    if (doc.ocr_confidence != null) sub.push(`OCR confidence ${Math.round(doc.ocr_confidence)}%`);
    li.append(el("div", "sub", sub.join(" · ")));
    tl.append(li);
    const li2 = el("li", "", `Found ${t.rule_count} personal detail${t.rule_count === 1 ? "" : "s"} with rules and checksums` +
      (t.llm_check_ok ? `, and ${t.llm_count} more with the local AI check` : " (local AI check unavailable)"));
    li2.append(el("div", "sub", `${t.detect_seconds.toFixed(1)} s`));
    tl.append(li2);
  } else if (doc) {
    tl.append(el("li", "", "Used the letter you already attached"));
  }
  const li3 = el("li", "", `Replaced them with placeholders and asked the local model (${t.model.replace(/-GGUF$/i, "")})`);
  li3.append(el("div", "sub", `${t.answer_seconds.toFixed(1)} s`));
  tl.append(li3);
  tl.append(el("li", "", "Put your real details back into the answer, on this laptop"));
  s1.append(tl);
  d.append(s1);

  // 2. Hidden items (editable)
  const s2 = el("div", "scene");
  s2.append(el("h4", "", "Hidden from the AI"));
  const table = el("ul", "items");
  s2.append(table);
  const hideRow = el("div", "hide-more");
  const input = el("input");
  input.type = "text";
  input.placeholder = "Hide something else (e.g. a name it missed)";
  const add = el("button", "btn", "Hide");
  add.type = "button";
  hideRow.append(input, add);
  s2.append(hideRow);
  s2.append(el("p", "note", "Changes apply to your next question and to the cloud brief below."));
  d.append(s2);

  // 3. What the local model saw
  const s3 = el("div", "scene");
  s3.append(el("h4", "", "What the AI saw"));
  const seen = el("pre", "box");
  fillWithPlaceholders(seen, t.model_input);
  s3.append(seen);
  d.append(s3);

  const drawItems = (entities, redacted) => {
    table.replaceChildren();
    const byPh = new Map();
    for (const e of entities) {
      const prev = byPh.get(e.placeholder);
      if (!prev) byPh.set(e.placeholder, { ...e });
      else {
        if (e.text.length > prev.text.length) prev.text = e.text;
        prev.uncertain = prev.uncertain && e.uncertain;
        if (e.source === "local_llm") prev.source = e.source;
      }
    }
    if (!byPh.size) table.append(el("li", "empty", "Nothing personal was found."));
    for (const e of byPh.values()) {
      const li = el("li", e.hidden ? "" : "shown");
      const main = el("div", "item-main");
      const top = el("div", "item-top");
      top.append(el("span", "val", e.text), el("span", "kind", e.label_name));
      if (e.uncertain) top.append(el("span", "tag check", "check"));
      if (e.source === "local_llm") top.append(el("span", "tag ai", "found by AI"));
      main.append(top, el("div", "ph", e.hidden ? `AI sees ${e.placeholder}` : "AI sees the real value"));
      const btn = el("button", "link-btn", e.hidden ? "Show to AI" : "Hide again");
      btn.type = "button";
      btn.addEventListener("click", async () => {
        try {
          const r = await invoke("set_hidden", { id: e.id, hidden: !e.hidden });
          drawItems(r.entities, r.redacted);
        } catch (err) { btn.textContent = String(err); }
      });
      li.append(main, btn);
      table.append(li);
    }
    if (redacted) fillWithPlaceholders(seen, `Letter:\n${redacted}`);
  };
  drawItems(t.entities);
  add.addEventListener("click", async () => {
    if (!input.value.trim()) return;
    try {
      const r = await invoke("hide_text", { text: input.value.trim() });
      input.value = "";
      drawItems(r.entities, r.redacted);
    } catch (err) { input.value = ""; input.placeholder = String(err); }
  });
  input.addEventListener("keydown", (e) => { if (e.key === "Enter") add.click(); });

  // 4. Optional cloud brief
  d.append(renderCloud());
  return d;
}

function fillWithPlaceholders(node, text) {
  node.replaceChildren();
  for (const part of text.split(/(\[[A-Z_]+_\d+\])/)) {
    node.append(/^\[[A-Z_]+_\d+\]$/.test(part) ? el("span", "ph-inline", part) : document.createTextNode(part));
  }
}

function renderCloud() {
  const s = el("div", "scene");
  s.append(el("h4", "", "Want a longer answer from a cloud AI?"));
  const p = el("p", "note", status?.cloud_configured
    ? `Optional. The local model picks only the lines your question needs; you see exactly what would be sent to ${status.cloud_model} before anything leaves.`
    : "Optional and off. Add CLOUD_API_KEY to .env to enable it. You can still preview the minimal brief that would be sent.");
  s.append(p);
  const row = el("div", "row");
  const prep = el("button", "btn", "Prepare minimal brief");
  prep.type = "button";
  row.append(prep);
  s.append(row);
  const out = el("div");
  s.append(out);

  prep.addEventListener("click", async () => {
    prep.disabled = true;
    prep.textContent = "Local AI is choosing lines…";
    out.replaceChildren();
    try {
      const brief = await invoke("prepare_brief");
      const box = el("pre", "box");
      fillWithPlaceholders(box, brief.outgoing);
      const pct = Math.round((100 * brief.outgoing.length) / Math.max(1, brief.original_chars));
      out.append(el("p", "note", `Exactly this would leave your laptop: ${brief.selected.length} of ${brief.sentences.length} lines, ${pct}% of the letter${brief.fallback ? " (the local AI could not choose, so all lines are included)" : ""}.`), box);
      const r2 = el("div", "row");
      const sendBtn = el("button", "btn primary", status?.cloud_configured ? `Send to ${status.cloud_model}` : "Send (cloud is off)");
      sendBtn.type = "button";
      sendBtn.disabled = !status?.cloud_configured;
      r2.append(sendBtn);
      out.append(r2);
      sendBtn.addEventListener("click", async () => {
        sendBtn.disabled = true;
        sendBtn.textContent = "Checking for leaks, then sending…";
        try {
          const r = await invoke("send_brief", { approved: brief.outgoing });
          if (r.kind === "blocked") {
            out.append(el("p", "error-text", `Blocked: ${r.leaks.map((l) => l.placeholder).join(", ")} would still be visible. Nothing was sent.`));
          } else {
            out.append(el("div", "cloud-answer", r.text));
            out.append(el("p", "note", `Sent ${r.sent_chars} characters. Names were restored on this laptop.`));
          }
        } catch (e) {
          out.append(el("p", "error-text", String(e)));
        }
        sendBtn.textContent = "Sent";
      });
    } catch (e) {
      out.append(el("p", "error-text", String(e)));
    }
    prep.disabled = false;
    prep.textContent = "Prepare minimal brief again";
  });
  return s;
}

// ------------------------------------------------------------------ init --
if (tauri?.event?.listen) {
  tauri.event.listen("progress", (e) => progressTarget?.update(e.payload));
}
updateComposer();
refreshStatus();
setInterval(refreshStatus, 10000);
q.focus();
