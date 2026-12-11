//! Debug helper: cargo run -p pipeline --example dbg -- <file>
//! Prints how the file was read, what was detected and the pseudonymised text.
fn main() {
    let path = std::env::args().nth(1).expect("file path");
    let bytes = std::fs::read(&path).unwrap();
    let ex = pipeline::extract::extract(&path, &bytes).unwrap_or_else(|e| panic!("{e}"));
    eprintln!("method={} pages={} ocr_pages={} conf={:?} {:.1}s", ex.method, ex.pages, ex.ocr_pages, ex.ocr_confidence, ex.seconds);
    let s = pipeline::Session::new(&ex.text);
    for e in s.entities() { println!("{:?} {:?} -> {} unc={}", e.label, e.text, e.placeholder, e.uncertain); }
    println!("-----\n{}", s.pseudonymise(&ex.text));
}
