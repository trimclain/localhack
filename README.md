# Privacy Avatar

> **AI should understand your problem. Not need your identity.**

You get a letter from the Ausländerbehörde, the Finanzamt or your landlord. It's in dense German, it has a deadline, and it carries your name, address, passport number and date of birth. AI could explain it in seconds, but only if you hand all of that over.

**Privacy Avatar lets you ask anyway.** Snap a photo of the letter, ask your question, and get a clear answer. Your personal details never reach the AI: it only meets your stand-in.

Built in Rust for **Local Hack for Local AI** (Copernicus Berlin × AMD). It runs fully on your laptop with **AMD Lemonade**, on an ordinary 8 GB machine, with no internet needed.

---

## How it works

```mermaid
flowchart LR
    A[📷 Photo, scan or PDF] --> B[Read<br/>OCR on your laptop]
    B --> C[Hide<br/>names, IDs, addresses<br/>→ placeholders]
    C --> D[Answer<br/>small local AI<br/>via Lemonade]
    D --> E[Restore<br/>your real details<br/>put back locally]
    E --> F[💬 Your answer]
```

1. **Read.** Text PDFs, phone-scanned PDFs and photos are read on your device (Tesseract OCR, German + English, rotated photos straightened).
2. **Hide.** Every personal detail becomes a typed placeholder: `Arjun Mehta` → `[PERSON_1]`, `Z4819275` → `[PASSPORT_1]`. The same person gets the same placeholder throughout, so the letter still makes sense.
3. **Answer.** A small local model (Qwen3 1.7B on Lemonade) reads the placeholder version and explains what the letter wants, the deadline, the amount and what to do next.
4. **Restore.** Your real names go back into the answer, on your laptop. The AI never saw them.

## What you see

A chat. Attach the letter and ask your question in the same box:

> **You:** *What do I need to send and by when?* 📎 `letter_scan.pdf`
>
> **Privacy Avatar:** Send your enrolment certificate, proof of health insurance and proof of 992,00 EUR a month.
> **Deadline** 09.01.2027 · **Amount** 992,00 EUR
> Questions? Email Frau Petra Lehmann.
> 🔒 *Answered on this laptop · nothing left your device*

What the model actually saw:

```
Sehr geehrter Herr [PERSON_1],
Reisepass-Nr.: [PASSPORT_1]
Geburtsdatum: [DATE_OF_BIRTH_1], Geburtsort [BIRTH_PLACE_1]
… bis spätestens 09.01.2027 …  Frau [PERSON_2]
```

Curious? Open **Behind the scenes** under any answer to see how the letter was read, every detail that was hidden (with one-click show/hide), and the exact text the model saw.

## The question that shaped it

Our advisor council asked the question every judge will ask:

> **"If a local model can read the letter, why send anything out at all?"**

So we don't. Privacy Avatar is **local by default**: the most important AI work (understanding the letter, deciding what is personal and answering) runs on Lemonade on your own machine. A cloud model is an optional escalation for harder questions, and even then it gets a minimal brief: only the lines your question needs, with identities swapped out, shown to you word by word before anything is sent.

## Why it works

- **Two layers of detection.** Fast rules with checksums (IBAN, tax ID, passport lines) and 40+ German form fields (Reisepass-Nr., Aufenthaltstitel, Geburtsort, SV-Nummer…), then a local AI double-check for anything the rules missed.
- **Small model, narrow jobs.** A 1.7B model can't write legal essays reliably, so it gets short, structured tasks with JSON-schema-constrained output. That's why it runs on an 8 GB laptop.
- **Honest by design.** No "100% safe" claims. You can check everything that was hidden, and we measure what we miss.
- **Safe by construction.** The key map lives in memory only, and the cloud `send()` only accepts a brief that passed a leak check, enforced by Rust's type system.

## Results so far

Measured on fake, labelled German letters, including a phone-scanned PDF and a rotated photo:

| | |
|---|---|
| Personal details caught, letters the rules were written on | **66 / 66** |
| Personal details caught, new letters it had never seen | **21 / 23** with the local AI check, 23 / 23 after fixing the gaps it found |
| OCR speed | ~2.5 s per page |
| Full answer from a scanned letter | ~50–70 s on a laptop, fully offline |

## Tech

**Rust** · **Tauri 2** (Windows, macOS, Linux) · **AMD Lemonade** with **Qwen3-1.7B** (GGUF, 4-bit) · **Tesseract** + **PDFium** for OCR · plain HTML/CSS/JS UI, no cloud dependencies.

```
crates/pipeline   read, detect, pseudonymise, restore (no network)
crates/local      Lemonade client (loopback only)
crates/flow       one call: ask(letter, question)
crates/bridge     optional cloud brief, leak-checked
crates/eval       leak and recall measurements
src-tauri, ui     the desktop app
```

## Try it

```powershell
# One-time: OCR tools + the local model (Lemonade must be running)
powershell -ExecutionPolicy Bypass -File scripts\setup.ps1      # macOS/Linux: scripts/setup.sh

# Run the app
cargo run -p privacy-avatar

# Or the same flow from the terminal
cargo run -p flow --bin ask -- data/letters/07_aufenthalt_scan.pdf "What do I need to send and by when?"
```

Needs Rust and, on Windows, the Visual Studio C++ Build Tools. All sample letters in `data/` are made up.

## What's next

1. **Your own language, fully:** answers already follow the language you ask in; next, a full translation of the letter itself.
2. **More letters:** payslips, Anmeldung, health insurance, rental contracts.
3. **For advice centres:** student services, tenant associations and migrant counselling, all running on their own hardware.
4. **Agent privacy gateway:** the same "stand-in" layer between AI agents and the tools they call.

---

*Built at Local Hack for Local AI, December 2026. Shaped by a five-advisor review ("council") of the original idea.*
