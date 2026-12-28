//! Measure SyncTeX on a generated project. Send stdout to a file for exact
//! before/after comparisons of source-to-PDF and PDF-to-source coordinates.
use std::{hint::black_box, path::PathBuf, time::Instant};
use vt_texlog::SyncTex;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let map = args.next().expect("missing sync file");
    let root = args.next().expect("missing project directory");
    anyhow::ensure!(
        root.is_absolute(),
        "pass the absolute TeX working directory"
    );
    let mut load = Vec::new();
    for _ in 0..7 {
        let t = Instant::now();
        let sync = SyncTex::load(&map, &root)?;
        load.push(t.elapsed().as_secs_f64() * 1e3);
        black_box(sync);
    }
    let sync = SyncTex::load(&map, &root)?;
    let mut paths: Vec<_> = sync
        .input_files()
        .into_iter()
        .filter(|f| f.starts_with(&root) && f.extension().is_some_and(|e| e == "tex"))
        .collect();
    paths.sort();
    paths.dedup();
    assert!(!paths.is_empty(), "{sync:?}");
    eprintln!("{sync:?}, {} TeX sources, load {load:?}", paths.len());
    let mut queries = Vec::new();
    for p in &paths {
        let lines = std::fs::read_to_string(p)?.lines().count() as u32;
        queries.extend((1..=lines + 1).map(|n| (p, n)));
    }
    let t = Instant::now();
    let first_query = sync.forward(queries[0].0, queries[0].1);
    let setup = t.elapsed();
    let first: Vec<_> = queries
        .iter()
        .map(|(file, n)| sync.forward(file, *n))
        .collect();
    assert_eq!(first_query, first[0]);
    eprintln!(
        "{} lines, first query {:.3} ms and full sweep together {:.3} ms",
        queries.len(),
        setup.as_secs_f64() * 1e3,
        t.elapsed().as_secs_f64() * 1e3
    );
    let centers: Vec<_> = first
        .iter()
        .filter_map(|boxes| boxes.first())
        .map(|b| (b.page, b.x + b.w / 2.0, b.y + b.h / 2.0))
        .collect();
    let locations: Vec<_> = centers
        .iter()
        .map(|&(p, x, y)| sync.inverse(p, x, y))
        .collect();
    let mut forwards = vec![];
    let mut inverses = vec![];
    for _ in 0..7 {
        let t = Instant::now();
        for ((file, n), out) in queries.iter().zip(&first) {
            assert_eq!(sync.forward(file, *n), *out);
        }
        forwards.push(t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        for (&(p, x, y), expected) in centers.iter().zip(&locations) {
            assert_eq!(sync.inverse(p, x, y), *expected);
        }
        inverses.push(t.elapsed().as_secs_f64() * 1e3);
    }
    eprintln!("forward {forwards:?} inverse {inverses:?}");
    serde_json::to_writer(std::io::stdout().lock(), &(first, locations))?;
    Ok(())
}
