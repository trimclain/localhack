//! Leak and size evaluation on the fake labelled letters.
//!
//! Usage:
//!   cargo run -p eval                 # detection only (deterministic, fast)
//!   cargo run -p eval -- --select     # also run Lemonade sentence selection
//!   cargo run -p eval -- --llm        # also run the local-AI detection pass
//!   cargo run -p eval -- --dir data/unseen   # letters not used while writing rules
//!
//! For every letter it counts labelled sensitive values that still appear in
//! the outgoing text. Misses are printed by label only, never by value.

use pipeline::{Label, Session};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Labels {
    question: String,
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    label: String,
    text: String,
}

fn appears(outgoing: &str, item: &Item) -> bool {
    let numeric = Label::parse(&item.label).is_some_and(|l| l.is_numeric());
    if numeric {
        let c = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        c(outgoing).contains(&c(&item.text))
    } else {
        outgoing.to_lowercase().contains(&item.text.to_lowercase())
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let select = args.iter().any(|a| a == "--select");
    let llm = args.iter().any(|a| a == "--llm");
    let dir = args.iter().position(|a| a == "--dir").and_then(|i| args.get(i + 1)).map(PathBuf::from).unwrap_or_else(|| root().join("data"));
    let base = std::env::var("LEMONADE_BASE_URL").unwrap_or_else(|_| "http://localhost:13305/api/v1".into());
    let model = std::env::var("LOCAL_MODEL").unwrap_or_else(|_| "Qwen3-1.7B-GGUF".into());
    let client = local::LemonadeClient::new(&base, &model).expect("loopback Lemonade URL");

    let letters_dir = dir.join("letters");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&letters_dir)
        .expect("data/letters exists")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| matches!(x.to_str(), Some("txt" | "pdf" | "jpg" | "png"))))
        .collect();
    files.sort();

    let mut per_label: BTreeMap<String, (usize, usize)> = BTreeMap::new(); // (total, leaked)
    let (mut total_items, mut total_leaked) = (0, 0);
    let (mut chars_orig, mut chars_redacted, mut chars_minimal) = (0, 0, 0);

    println!("{:<22} {:>6} {:>7} {:>9} {:>9}", "letter", "items", "leaked", "redacted", "minimal");
    for path in &files {
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        // Same extraction as the app: text, PDF text layer, or OCR for scans/photos.
        let bytes = std::fs::read(path).expect("read letter");
        let text = pipeline::extract::extract(&path.to_string_lossy(), &bytes).expect("extract").text;
        let labels: Labels = serde_json::from_str(
            &std::fs::read_to_string(dir.join("labels").join(format!("{stem}.json"))).expect("labels file"),
        )
        .expect("valid labels json");

        let mut session = Session::new(&text);
        if llm {
            // Detection layer 2, as in the app.
            let redacted = session.pseudonymise(&text);
            match local::find_missed(&client, &redacted).await {
                Ok(found) => {
                    let n = found.iter().filter(|f| Label::parse(&f.kind).is_some_and(|l| session.add_found(&f.text, l))).count();
                    eprintln!("  {stem}: local AI added {n} item(s)");
                }
                Err(e) => eprintln!("  {stem}: local AI check failed: {e}"),
            }
        }
        session.absorb_question(&labels.question);
        let sentences = session.sentences();
        let redacted = sentences.join("\n");

        let minimal = if select {
            let q = session.pseudonymise(&labels.question);
            let sel = local::select_sentences(&client, &q, &sentences).await;
            let picked: Vec<String> = sel.indices.iter().map(|&i| sentences[i].clone()).collect();
            if sel.fallback {
                eprintln!("  {stem}: selection fell back to all sentences");
            }
            Some(picked.join("\n"))
        } else {
            None
        };

        let mut leaked = 0;
        for item in &labels.items {
            let e = per_label.entry(item.label.clone()).or_default();
            e.0 += 1;
            if appears(&redacted, item) {
                e.1 += 1;
                leaked += 1;
                eprintln!("  {stem}: missed a {} item", item.label);
            }
        }
        total_items += labels.items.len();
        total_leaked += leaked;
        chars_orig += text.chars().count();
        chars_redacted += redacted.chars().count();
        let min_pct = minimal.as_ref().map(|m| {
            chars_minimal += m.chars().count();
            format!("{:.0}%", 100.0 * m.chars().count() as f64 / text.chars().count() as f64)
        });
        println!(
            "{:<22} {:>6} {:>7} {:>8.0}% {:>9}",
            stem,
            labels.items.len(),
            leaked,
            100.0 * redacted.chars().count() as f64 / text.chars().count() as f64,
            min_pct.unwrap_or_else(|| "-".into()),
        );
        let _ = session.summary(); // counts only; safe to log if needed
    }

    println!("\nRecall per label (items caught / labelled):");
    for (label, (total, leaked)) in &per_label {
        println!("  {:<14} {:>2}/{:<2} {:>5.0}%", label, total - leaked, total, 100.0 * (total - leaked) as f64 / *total as f64);
    }
    println!(
        "\nTotal: {} of {} labelled items leaked ({:.0}% recall). Outgoing size: redacted {:.0}% of original{}.",
        total_leaked,
        total_items,
        100.0 * (total_items - total_leaked) as f64 / total_items as f64,
        100.0 * chars_redacted as f64 / chars_orig as f64,
        if select { format!(", minimal brief {:.0}%", 100.0 * chars_minimal as f64 / chars_orig as f64) } else { String::new() }
    );
}
