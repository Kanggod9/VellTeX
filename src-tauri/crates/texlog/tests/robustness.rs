//! No-panic tests on truncated/mutated/random input, and performance checks.

use vt_texlog::{count_project, count_text, parse_bibtex_log, parse_latex_log, SyncTex};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn fixture(p: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(p)
}

/// Small deterministic PRNG (xorshift64*).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

const LOGS: &[&str] = &[
    "errors/main.run1.log",
    "errors/main.narrow.log",
    "errors/main.final.log",
    "missingpkg/main.log",
    "fontspec/main.log",
    "ctrlchar/main.log",
    "noend/main.log",
    "capacity/main.log",
    "nopages/main.log",
    "biblatex/main.run1.log",
    "biblatex_ok/main.log",
];

const SPECIAL: &[&str] = &[
    "(",
    ")",
    "! ",
    "l.12 ",
    "<*>",
    "./a.tex:3: ",
    "Runaway argument?\n",
    "Overfull \\hbox (1pt too wide) in paragraph at lines 1--2\n",
    "Package x Warning: ",
    "(x)     ",
    "\n",
    "\n\n",
    "é",
    "−",
    "\u{0}",
    "\r\n",
    "LaTeX Warning: Citation `",
    "\"",
    "[1]",
];

fn mutate(rng: &mut Rng, text: &str) -> String {
    let mut s: Vec<char> = text.chars().collect();
    for _ in 0..(1 + rng.below(40)) {
        let pos = rng.below(s.len() + 1);
        match rng.below(4) {
            0 if !s.is_empty() => {
                let end = (pos + rng.below(200)).min(s.len());
                s.drain(pos.min(end)..end);
            }
            1 => {
                let ins = SPECIAL[rng.below(SPECIAL.len())];
                for (k, c) in ins.chars().enumerate() {
                    s.insert(pos + k, c);
                }
            }
            2 => s.truncate(pos),
            _ => {
                if pos < s.len() {
                    s[pos] = char::from_u32(rng.next() as u32 % 0x250).unwrap_or('?');
                }
            }
        }
    }
    s.into_iter().collect()
}

#[test]
fn latex_and_bib_logs_never_panic() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let root = fixture("errors");
    for name in LOGS {
        let log =
            String::from_utf8_lossy(&std::fs::read(fixture(name)).expect("read")).into_owned();
        // every prefix length at coarse granularity
        let bytes = log.as_bytes();
        for cut in (0..bytes.len()).step_by(997) {
            let t = String::from_utf8_lossy(&bytes[..cut]);
            let _ = parse_latex_log(&t, &root);
        }
        for _ in 0..60 {
            let m = mutate(&mut rng, &log);
            let s = parse_latex_log(&m, &root);
            assert!(s.errors + s.warnings + s.typesetting <= s.entries.len());
            let _ = parse_bibtex_log(&m, &root);
        }
    }
    for name in [
        "errors/main.blg",
        "errors/missing_db.blg",
        "biblatex/main.blg",
        "biblatex_ok/main.blg",
    ] {
        let blg = std::fs::read_to_string(fixture(name)).expect("read");
        for _ in 0..200 {
            let m = mutate(&mut rng, &blg);
            let _ = parse_bibtex_log(&m, &root);
        }
    }
    // pure garbage
    for _ in 0..300 {
        let n = rng.below(3000);
        let g: String = (0..n)
            .map(|_| match rng.below(6) {
                0 => '(',
                1 => ')',
                2 => '\n',
                3 => '!',
                _ => char::from_u32(32 + rng.next() as u32 % 0x3000).unwrap_or(' '),
            })
            .collect();
        let _ = parse_latex_log(&g, Path::new(""));
        let _ = parse_bibtex_log(&g, Path::new(""));
        let _ = count_text(&g);
    }
    let deep = "(".repeat(100_000) + &")".repeat(100_000);
    let _ = parse_latex_log(&deep, Path::new("."));
    let long_line = "x".repeat(79).repeat(2000);
    let _ = parse_latex_log(&long_line, Path::new("."));
}

#[test]
fn synctex_never_panics() {
    let mut rng = Rng(42);
    let base = fixture("good");
    let gz = std::fs::read(base.join("pdftex.synctex.gz")).expect("gz");
    for cut in (0..gz.len()).step_by(1499) {
        if let Ok(st) = SyncTex::from_bytes(&gz[..cut], &base) {
            let _ = st.forward(Path::new("chapters/c1.tex"), 22);
            let _ = st.inverse(1, 200.0, 300.0);
        }
    }
    let plain = std::fs::read_to_string(base.join("pdftex.synctex")).expect("plain");
    for _ in 0..80 {
        let m = mutate(&mut rng, &plain);
        if let Ok(st) = SyncTex::from_bytes(m.as_bytes(), &base) {
            for line in [0u32, 1, 22, 99, u32::MAX] {
                let _ = st.forward(Path::new("chapters/c1.tex"), line);
            }
            for p in 0..9 {
                let _ = st.inverse(p, rng.below(700) as f64, rng.below(900) as f64);
            }
        }
    }
    for _ in 0..200 {
        let n = rng.below(2000);
        let bytes: Vec<u8> = (0..n).map(|_| (rng.next() & 0xff) as u8).collect();
        let _ = SyncTex::from_bytes(&bytes, &base);
        let mut with_header = b"SyncTeX Version:1\nContent:\n{1\n".to_vec();
        with_header.extend_from_slice(&bytes);
        if let Ok(st) = SyncTex::from_bytes(&with_header, &base) {
            let _ = st.forward(Path::new("a.tex"), 1);
            let _ = st.inverse(1, 1.0, 1.0);
        }
    }
    assert!(SyncTex::load(Path::new("does/not/exist.synctex.gz"), &base).is_err());
}

#[test]
fn wordcount_never_panics() {
    let mut rng = Rng(7);
    let tokens = [
        "\\begin{",
        "\\end{",
        "}",
        "{",
        "[",
        "]",
        "$",
        "$$",
        "\\[",
        "\\]",
        "\\(",
        "\\)",
        "\\verb|",
        "%",
        "\n",
        "\\section",
        "\\caption",
        "\\footnote",
        "figure",
        "equation",
        "verbatim",
        "word ",
        "\\",
        "\\\\",
        "\\'",
        "\\input{",
        "\\newcommand{",
        "\\def\\x",
        "#",
        "&",
        "é",
        "中",
        "\\ss",
        "\\item[",
        "\\cite{",
        "\\href{",
    ];
    for _ in 0..3000 {
        let n = rng.below(60);
        let s: String = (0..n).map(|_| tokens[rng.below(tokens.len())]).collect();
        let _ = count_text(&s);
    }
    let _ = count_text(&"\\textbf{".repeat(20_000));
    let _ = count_text(&"{".repeat(200_000));
    let _ = count_text(&"\\caption{".repeat(5_000));
    let _ = count_text(&"\\footnote{\\section{".repeat(5_000));
    let _ = count_text(&"\\begin{figure}".repeat(3_000));
    assert!(count_project(Path::new("no/such/dir"), Path::new("main.tex")).is_err());
}

#[test]
fn perf_5mb_log() {
    let log = std::fs::read_to_string(fixture("errors/main.run1.log")).expect("read");
    let (head, body) = log.split_at(log.find("(./main.tex").expect("body"));
    let mut big = String::with_capacity(5_300_000);
    big.push_str(head);
    while big.len() < 5_000_000 {
        big.push_str(body);
        big.push('\n');
    }
    let root = fixture("errors");
    let _ = parse_latex_log(&big, &root); // warm up regex compilation
    let t = Instant::now();
    let s = parse_latex_log(&big, &root);
    let el = t.elapsed();
    println!(
        "parsed {:.1} MB log ({} entries after dedup) in {el:?}",
        big.len() as f64 / 1e6,
        s.entries.len()
    );
    assert!(s.errors >= 14);
    if !cfg!(debug_assertions) {
        assert!(el.as_millis() < 50, "5 MB log took {el:?}");
    }
}
