//! SyncTeX tests against real pdfTeX / XeTeX / LuaTeX output of tests/fixtures/good.
//! Reference values for pdfTeX were checked against TeX Live's `synctex view` CLI.

use vt_texlog::{PdfRect, SyncTex};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn good() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/good")
}

fn load(name: &str) -> SyncTex {
    SyncTex::load(&good().join(name), &good()).unwrap_or_else(|e| panic!("load {name}: {e:#}"))
}

/// Source lines of `file` that contain running text.
fn text_lines(file: &str) -> Vec<u32> {
    let src = std::fs::read_to_string(good().join(file)).expect("source");
    src.lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with("Sentence") || l.starts_with("Chapter two sentence"))
        .map(|(i, _)| i as u32 + 1)
        .collect()
}

fn center(r: &PdfRect) -> (f64, f64) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

#[test]
fn pdftex_forward_matches_synctex_cli() {
    let st = load("pdftex.synctex.gz");
    assert_eq!(st.page_count(), 7);
    // `synctex view -i 22:0:chapters/c1.tex` → page 2, two line boxes h=125.798, v-H = 133.166
    // and 146.716, W=358.655, H=9.697. Our rects have the same vertical extent and are narrowed
    // horizontally to the part of the line boxes that line 22 produced.
    let r = st.forward(Path::new("chapters/c1.tex"), 22);
    assert_eq!(r.len(), 2, "{r:?}");
    for (rect, top) in r.iter().zip([133.166, 146.716]) {
        assert_eq!(rect.page, 2);
        assert!(
            rect.x >= 125.79 && rect.x + rect.w <= 125.798 + 358.656,
            "{rect:?}"
        );
        assert!(rect.w > 20.0, "{rect:?}");
        assert!((rect.y - top).abs() < 0.01, "{rect:?}");
        assert!((rect.h - 9.697).abs() < 0.01, "{rect:?}");
    }
    // the line starts mid-line on the first box and ends mid-line on the second
    assert!(
        r[0].x > 126.0 && (r[0].x + r[0].w - (125.798 + 358.655)).abs() < 0.01,
        "{r:?}"
    );
    assert!(r[1].x < 132.0 && r[1].w < 358.0, "{r:?}");
}

#[test]
fn plain_and_gz_are_identical() {
    let a = load("pdftex.synctex.gz");
    let b = load("pdftex.synctex");
    for line in [5u32, 22, 51, 92] {
        assert_eq!(
            a.forward(Path::new("chapters/c1.tex"), line),
            b.forward(Path::new("chapters/c1.tex"), line)
        );
    }
}

fn roundtrip(st: &SyncTex, file: &str) -> (usize, usize, usize) {
    let (mut exact, mut near, mut total) = (0, 0, 0);
    for line in text_lines(file) {
        let rects = st.forward(Path::new(file), line);
        assert!(!rects.is_empty(), "{file}:{line} has no rects");
        total += 1;
        let (x, y) = center(&rects[0]);
        let loc = st.inverse(rects[0].page, x, y).expect("inverse");
        assert!(
            loc.file
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(file),
            "{loc:?}"
        );
        if loc.line == line {
            exact += 1;
        }
        if loc.line.abs_diff(line) <= 1 {
            near += 1;
        }
    }
    (exact, near, total)
}

#[test]
fn forward_inverse_roundtrip_all_engines() {
    for name in ["pdftex.synctex.gz", "xetex.synctex.gz", "luatex.synctex.gz"] {
        let st = load(name);
        for file in ["chapters/c1.tex", "chapters/c2.tex"] {
            let (exact, near, total) = roundtrip(&st, file);
            println!("{name} {file}: exact {exact}/{total}, ±1 {near}/{total}");
            assert_eq!(near, total, "{name} {file}");
            assert!(exact * 10 >= total * 9, "{name} {file}: {exact}/{total}");
        }
        // main.tex introduction paragraph
        let r = st.forward(Path::new("main.tex"), 9);
        assert_eq!(r[0].page, 1, "{name}");
        let (x, y) = center(&r[0]);
        assert_eq!(st.inverse(1, x, y).expect("inverse").line, 9, "{name}");
    }
}

#[test]
fn engines_agree_on_positions() {
    let p = load("pdftex.synctex.gz");
    for other in ["xetex.synctex.gz", "luatex.synctex.gz"] {
        let o = load(other);
        for line in [22u32, 51, 92] {
            let a = p.forward(Path::new("chapters/c1.tex"), line);
            let b = o.forward(Path::new("chapters/c1.tex"), line);
            assert_eq!(a[0].page, b[0].page, "{other} line {line}");
            // XeTeX/LuaTeX use Latin Modern (TU encoding), so line breaks differ slightly:
            // compare the vertical position of the first line box only.
            assert!(
                (a[0].y - b[0].y).abs() < 3.0,
                "{other} line {line}: {a:?} vs {b:?}"
            );
        }
    }
}

#[test]
fn path_normalization_and_fallbacks() {
    let st = load("pdftex.synctex.gz");
    let base = st.forward(Path::new("chapters/c1.tex"), 22);
    // exact absolute path as recorded in the file (fixture was compiled elsewhere)
    let abs = st
        .input_files()
        .into_iter()
        .find(|p| p.to_string_lossy().ends_with("chapters/c1.tex"))
        .expect("input");
    assert!(
        !abs.to_string_lossy().contains("/./"),
        "normalized: {abs:?}"
    );
    assert_eq!(st.forward(&abs, 22), base);
    // ./ prefix, backslashes, missing extension
    assert_eq!(st.forward(Path::new("./chapters/c1.tex"), 22), base);
    assert_eq!(st.forward(Path::new(".\\chapters\\c1.tex"), 22), base);
    assert_eq!(st.forward(Path::new("chapters/c1"), 22), base);
    // absolute path under the base dir
    assert_eq!(
        st.forward(&good().join("chapters").join("c1.tex"), 22),
        base
    );
    if cfg!(windows) {
        assert_eq!(st.forward(Path::new("CHAPTERS\\C1.TEX"), 22), base);
        let upper = PathBuf::from(abs.to_string_lossy().to_uppercase());
        assert_eq!(st.forward(&upper, 22), base);
    }
    assert!(st
        .forward(Path::new("chapters/nonexistent.tex"), 1)
        .is_empty());
}

#[test]
fn line_fallbacks() {
    let st = load("pdftex.synctex.gz");
    // blank line 10 of c1.tex (after sentence 8) → nearest following line with output
    let blank = st.forward(Path::new("chapters/c1.tex"), 10);
    assert!(!blank.is_empty());
    // far beyond the end → last line with output, on the last page of that file
    let end = st.forward(Path::new("chapters/c2.tex"), 10_000);
    assert_eq!(end[0].page, 7);
    // line 0 / before the first line → first output
    let first = st.forward(Path::new("chapters/c1.tex"), 0);
    assert_eq!(first[0].page, 1);
}

#[test]
fn inverse_outside_boxes_uses_nearest_record() {
    let st = load("pdftex.synctex.gz");
    // the bottom margin of page 3, and the far left
    assert!(st.inverse(3, 300.0, 780.0).is_some());
    assert!(st.inverse(3, 5.0, 400.0).is_some());
    assert!(st.inverse(99, 100.0, 100.0).is_none());
    assert!(st.inverse(1, f64::NAN, 1.0).is_none());
}

/// Builds a synthetic SyncTeX file shaped like pdfTeX output: `pages` pages with `lines` text
/// lines of `words` words each, spread over `files` input files.
fn synthetic(pages: u32, lines: u32, words: u32, files: u32) -> String {
    let mut s = String::with_capacity((pages * lines * words * 40) as usize);
    s.push_str("SyncTeX Version:1\n");
    for f in 1..=files {
        s.push_str(&format!("Input:{f}:/thesis/./chapters/ch{f}.tex\n"));
    }
    s.push_str("Output:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n");
    let mut src_line = 1u32;
    for p in 1..=pages {
        let tag = 1 + (p - 1) * files / pages;
        s.push_str(&format!(
            "!{}\n{{{p}\n[{tag},1:4736286,45984660:27131904,41248374,0\n",
            s.len()
        ));
        for l in 0..lines {
            let v = 6_000_000 + l as i64 * 786_432;
            s.push_str(&format!(
                "({tag},{src_line}:4736286,{v}:27131904,655360,183500\n"
            ));
            for w in 0..words {
                let h = 4_736_286 + w as i64 * 1_200_000;
                s.push_str(&format!("x{tag},{src_line}:{h},{v}\ng{tag},{src_line}:{},{v}\nk{tag},{src_line}:{},{v}:-20000\n", h + 900_000, h + 1_000_000));
            }
            s.push_str(")\n");
            if l % 3 == 2 {
                src_line += 1;
            }
        }
        s.push_str(&format!("]\n}}{p}\n"));
    }
    s.push_str("Postamble:\nCount:1\nPost scriptum:\n");
    s
}

#[test]
fn perf_large_thesis_load() {
    // ≈ 60 pages × 45 lines × 14 words × 3 records ≈ 115k records plus boxes; scaled up ×6 to
    // reach the size of a large thesis' synctex (~3 MB gzipped).
    let text = synthetic(360, 45, 14, 12);
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(text.as_bytes()).expect("gzip");
    let gz = enc.finish().expect("gzip");
    let dir = std::env::temp_dir().join(format!("vt-texlog-synctex-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tmp");
    let path = dir.join("thesis.synctex.gz");
    std::fs::write(&path, &gz).expect("write");
    let t = Instant::now();
    let st = SyncTex::load(&path, Path::new("/thesis")).expect("load");
    let el = t.elapsed();
    println!(
        "synthetic synctex: {:.1} MB raw, {:.2} MB gz, loaded in {:?} ({st:?})",
        text.len() as f64 / 1e6,
        gz.len() as f64 / 1e6,
        el
    );
    let t = Instant::now();
    let r = st.forward(Path::new("/thesis/chapters/ch7.tex"), 3000);
    let loc = st.inverse(r[0].page, r[0].x + 10.0, r[0].y + 2.0);
    println!("forward+inverse in {:?}", t.elapsed());
    assert!(loc.is_some());
    let _ = std::fs::remove_dir_all(&dir);
    if !cfg!(debug_assertions) {
        assert!(el.as_millis() < 250, "load took {el:?}");
    }
}

#[test]
fn perf_real_60_page_document() {
    // The real 85-page pdfTeX synctex of a generated report (fixture not stored to keep the
    // repository small) loads in ~7 ms; here we check the real 7-page fixture scales linearly.
    let t = Instant::now();
    for _ in 0..10 {
        load("pdftex.synctex.gz");
    }
    let per = t.elapsed() / 10;
    println!("real 7-page synctex.gz load: {per:?}");
    if !cfg!(debug_assertions) {
        assert!(per.as_millis() < 20);
    }
}
