//! Prints the diagnostics for a file: `cargo run --release --example dump -- file.tex`
use vt_lint::{LintOptions, Linter};
use std::time::Instant;

fn main() {
    let path = std::env::args().nth(1).expect("usage: dump <file.tex>");
    let text = std::fs::read_to_string(&path).expect("read file");
    let t = Instant::now();
    let linter = Linter::new();
    eprintln!("Linter::new: {:?}", t.elapsed());
    let opts = LintOptions::default();
    let t = Instant::now();
    let diags = linter.lint(&text, &opts);
    eprintln!("lint (cold): {:?}", t.elapsed());
    let t = Instant::now();
    let _ = linter.lint(&text, &opts);
    eprintln!("lint (warm): {:?}", t.elapsed());
    let utf16: Vec<u16> = text.encode_utf16().collect();
    for d in &diags {
        let snippet = String::from_utf16_lossy(&utf16[d.from..d.to.min(utf16.len())]);
        println!(
            "{:>6}-{:<6} {:?} {} [{}] {:?}: {} {:?}",
            d.from, d.to, d.severity, d.kind, d.rule, snippet, d.message, d.suggestions
        );
    }
    eprintln!("{} diagnostics", diags.len());
}
