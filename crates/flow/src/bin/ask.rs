//! Run the exact app flow from the command line:
//!   cargo run -p flow --bin ask -- <file> "<question>" [--json]
//! Prints progress, the answer, and what was hidden (labels and
//! placeholders; values only because this is your own terminal).

use flow::Assistant;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: ask <file> \"<question>\" [--json]");
        std::process::exit(2);
    }
    let json = args.iter().any(|a| a == "--json");
    let base = std::env::var("LEMONADE_BASE_URL").unwrap_or_else(|_| "http://localhost:13305/api/v1".into());
    let model = std::env::var("LOCAL_MODEL").unwrap_or_else(|_| "Qwen3-1.7B-GGUF".into());
    let client = local::LemonadeClient::new(&base, &model).expect("loopback Lemonade URL");
    let mut a = Assistant::new(client, None);
    let bytes = std::fs::read(&args[1]).expect("read file");
    let progress = |p: flow::Progress| eprintln!("  … {}", p.text);
    let turn = a.ask(Some((args[1].clone(), bytes)), &args[2], &progress).await;
    match turn {
        Ok(t) if json => println!("{}", serde_json::to_string_pretty(&t).unwrap()),
        Ok(t) => {
            let d = t.trace.document.as_ref().unwrap();
            println!("\nRead: {} ({} page(s), {} OCR, conf {:?}) in {:.1}s", d.method, d.pages, d.ocr_pages, d.ocr_confidence, d.read_seconds);
            println!("Hidden: {} by rules + {} by local AI (check ran: {}), {:.1}s", t.trace.rule_count, t.trace.llm_count, t.trace.llm_check_ok, t.trace.detect_seconds);
            for e in &t.trace.entities {
                println!("  {:<16} {:<18} {:?}{}", e.placeholder, e.label_name, e.text, if e.uncertain { "  (check)" } else { "" });
            }
            println!("\nANSWER ({:.1}s, total {:.1}s):\n  {}\n  Deadline: {}\n  Amount: {}\n  Next step: {}", t.trace.answer_seconds, t.trace.total_seconds, t.answer.answer, t.answer.deadline, t.answer.amount, t.answer.next_step);
            if !t.answer.unmatched.is_empty() {
                println!("  unmatched placeholders: {:?}", t.answer.unmatched);
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
