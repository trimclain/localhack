fn main() {
    let t = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    let s = pipeline::Session::new(&t);
    for e in s.entities() { println!("{:?} {:?} -> {} unc={}", e.label, e.text, e.placeholder, e.uncertain); }
    println!("-----\n{}", s.pseudonymise(&t));
}
