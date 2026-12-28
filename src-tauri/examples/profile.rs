//! Run with cargo run --manifest-path src-tauri/Cargo.toml --release --example profile --locked
//! Uses only generated scratch files and checked-in fixtures. Timings are informational.
use std::{fs, hint::black_box, path::Path, time::Instant};
use velltex_core::{
    bibwords::BibWordsCache,
    cloud,
    collab::{
        core::{Core, ORIGIN_INIT},
        files,
    },
    history, overleaf, project, search,
};

fn measure<T>(name: &str, samples: usize, mut f: impl FnMut() -> T) {
    let mut times = Vec::with_capacity(samples);
    for _ in 0..samples {
        let start = Instant::now();
        let result = black_box(f());
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        drop(result);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{}",
        serde_json::json!({ "name":name, "medianMs":times[times.len()/2], "samplesMs":times })
    );
}

fn main() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "vt-profile-{}-{}",
        std::process::id(),
        velltex_core::util::now_ms()
    ));
    fs::create_dir(&root)?;
    let result = workloads(&root);
    fs::remove_dir_all(root)?;
    result
}

fn workloads(dir: &Path) -> anyhow::Result<()> {
    let flat = dir.join("flat");
    let dense = dir.join("dense");
    fs::create_dir(&flat)?;
    fs::create_dir(&dense)?;
    let chapter = (0..1000)
        .map(|i| format!(
            "\\section{{Section {i}}}\\label{{s:{i}}}\nThe quick brown fox jumps over the lazy dog. \
             The frequency of the signal is $x_{i}$.\n\n"
        ))
        .collect::<String>();
    let doc =
        format!("\\documentclass{{article}}\n\\begin{{document}}\n{chapter}\\end{{document}}\n");
    for i in 0..500 {
        fs::write(
            flat.join(format!("file-{i:04}.tex")),
            format!("\\section{{Section {i}}}\nThe signal is visible. \\label{{lab:{i}}}\n"),
        )?;
    }
    let line = format!("{} needle ", "Δx 🦀 ".repeat(50)).repeat(2000);
    fs::write(dense.join("long.tex"), &line)?;
    measure("search-dense-2000", 5, || {
        let hits = search::search(&dense, "needle", false, true, false, 2000).unwrap();
        assert_eq!(hits.len(), 2000);
        assert_eq!(
            hits.last().unwrap().to as usize,
            line.encode_utf16().count() - 1
        );
        hits
    });
    measure("search-500", 7, || {
        let hits = search::search(&flat, "signal", false, false, true, 2000).unwrap();
        assert_eq!(hits.len(), 500);
        hits
    });
    measure("replace-no-match", 7, || {
        search::replace_all(&dense, "absent", "foo", false, true, false).unwrap()
    });
    measure("read-text", 15, || {
        project::read_text(&dense, "long.tex").unwrap()
    });
    measure("file-tree-500", 11, || project::file_tree(&flat));
    measure("bib-500", 5, || BibWordsCache::default().words(&flat));
    let bib = BibWordsCache::default();
    let _ = bib.words(&flat);
    measure("bib-cached", 11, || bib.words(&flat));
    measure("collab-scan-500", 7, || files::scan(&flat));
    let paths = files::scan(&flat);
    assert_eq!(paths.len(), 500);
    measure("collab-exact-500", 5, || {
        for file in &paths {
            assert!(files::disk_spelling(&flat, file).unwrap().1);
        }
    });
    measure("collab-import-500", 5, || {
        let mut core = Core::new(&flat, None).unwrap();
        core.import_folder(ORIGIN_INIT, None);
        assert_eq!(core.file_paths().len(), 500);
        core
    });
    let mut core = Core::new(&flat, None)?;
    core.import_folder(ORIGIN_INIT, None);
    let data = core.full_state();
    measure("collab-apply-500", 7, || {
        let mut other = Core::new(dir, None).unwrap();
        let fx = other.apply_update(&data, "peer:other").unwrap();
        assert_eq!(fx.changes.len(), 500);
        other
    });
    measure("collab-ingest-one", 11, || core.ingest_path(&paths[251]));
    large_update(dir);
    interchange(dir, &flat)?;
    let mut i = 0;
    measure("history-save", 7, || {
        i += 1;
        history::snapshot(dir, "main.tex", &format!("{doc}%{i}"), 120_000).unwrap()
    });
    large_history(&dir.join("versions"))?;
    let opts = vt_lint::LintOptions::default();
    let start = Instant::now();
    let linter = vt_lint::Linter::new();
    println!(
        "{}",
        serde_json::json!({"name":"linter-init","medianMs":start.elapsed().as_secs_f64()*1000.0})
    );
    measure("lint-first", 1, || linter.lint(&doc, &opts));
    measure("lint-after-edit", 9, || {
        i += 1;
        let changed = doc.replacen("Section 500", &format!("Section {i}"), 1);
        linter.lint(&changed, &opts)
    });
    measure("word-count", 9, || vt_texlog::count_text(&doc));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/texlog/tests/fixtures/good");
    let log = fs::read_to_string(fixture.join("main.log"))?.repeat(200);
    measure("log-200", 7, || vt_texlog::parse_latex_log(&log, &fixture));
    let sync = fixture.join("pdftex.synctex.gz");
    measure("sync-load", 11, || {
        vt_texlog::SyncTex::load(&sync, &fixture).unwrap()
    });
    let index = vt_texlog::SyncTex::load(&sync, &fixture)?;
    let main = fixture.join("main.tex");
    measure("sync-forward-inverse-1000", 7, || {
        for i in 1..=1000 {
            black_box(index.forward(&main, 1 + i % 40));
            black_box(index.inverse(1, 120.0, f64::from(i % 700)));
        }
    });
    let input = vt_docx::ExportInput {
        latex: doc,
        ..Default::default()
    };
    let out = dir.join("doc.docx");
    measure("docx-write", 5, || {
        vt_docx::latex_to_docx(&input, &out).unwrap()
    });
    measure("docx-read", 5, || {
        vt_docx::docx_to_latex(&out, dir, "media").unwrap()
    });
    Ok(())
}

fn interchange(dir: &Path, flat: &Path) -> anyhow::Result<()> {
    measure("cloud-scan-500", 7, || cloud::find_conflict_copies(flat));
    measure("compat-500", 5, || {
        let report = overleaf::check_compat(flat);
        assert_eq!(report.file_count, 500);
        report
    });
    let zip = dir.join("flat.zip");
    measure("export-zip-500", 5, || {
        assert_eq!(overleaf::export_zip(flat, &zip, None).unwrap(), 500);
    });
    let projects = dir.join("imports");
    fs::create_dir(&projects)?;
    measure("import-zip-500", 5, || {
        let root = overleaf::import_zip(&zip, &projects, None).unwrap();
        assert!(root.join("file-0499.tex").is_file());
        root
    });

    // A repeated figure (e.g. a logo in generated slides) after many image search paths.
    let root = dir.join("slides");
    fs::create_dir_all(root.join("fig63"))?;
    fs::write(root.join("fig63/logo.pdf"), b"placeholder")?;
    let paths = (0..64)
        .map(|i| format!("{{fig{i:02}/}}"))
        .collect::<String>();
    let refs = "\\includegraphics{logo}\n".repeat(1000);
    fs::write(root.join("main.tex"), format!(
        "\\documentclass{{beamer}}\n\\graphicspath{{{paths}}}\n\\begin{{document}}\n{refs}\\end{{document}}\n"
    ))?;
    measure("compat-repeated-figure", 5, || {
        let report = overleaf::check_compat(&root);
        assert_eq!(report.file_count, 2);
        assert!(report.issues.iter().all(|i| i.severity != "error"));
        report
    });
    Ok(())
}

// Isolate processing one large update from disk import and network latency.
fn large_update(dir: &Path) {
    use yrs::{Doc, Map, ReadTxn, StateVector, TextPrelim, Transact};
    let doc = Doc::new();
    let map = doc.get_or_insert_map("files");
    {
        let mut txn = doc.transact_mut();
        for i in 0..files::MAX_FILES {
            map.insert(
                &mut txn,
                format!("part-{i:04}.tex"),
                TextPrelim::new("shared"),
            );
        }
    }
    let data = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    measure("collab-apply-5000", 7, || {
        let mut core = Core::new(dir, None).unwrap();
        let fx = core.apply_update(&data, "peer:other").unwrap();
        assert_eq!(fx.changes.len(), files::MAX_FILES);
        assert_eq!(core.text("part-0000.tex").as_deref(), Some("shared"));
        core
    });
}

fn large_history(dir: &Path) -> anyhow::Result<()> {
    use std::io::Write;
    // Fifty labeled versions of a 500-file project, sharing one content object.
    history::add_baseline(dir, "main.tex", "shared")?;
    let mut entry = history::read_index(dir).pop().unwrap();
    let mut index = Vec::new();
    for v in 0..50 {
        entry.label = Some(format!("Version {v}"));
        for i in 0..500 {
            entry.file = format!("part-{i:04}.tex");
            serde_json::to_writer(&mut index, &entry)?;
            index.write_all(b"\n")?;
        }
    }
    fs::write(dir.join(".velltex/history/index.jsonl"), index)?;
    let file = "part-0499.tex";
    measure("history-identical-25k", 9, || {
        assert!(!history::snapshot(dir, file, "shared", 120_000).unwrap());
    });
    let mut n = 0;
    for (name, gap) in [("history-append-25k", 0), ("history-coalesce-25k", 120_000)] {
        measure(name, 7, || {
            n += 1;
            assert!(history::snapshot(dir, file, &format!("draft {n}"), gap).unwrap());
        });
    }
    assert_eq!(history::read_index(dir).len(), 25_007);
    Ok(())
}
