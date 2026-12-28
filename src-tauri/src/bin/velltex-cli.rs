//! velltex-cli — headless VellTeX compiler and benchmark runner.
//!
//! ```text
//! velltex-cli compile <project-dir> [--main main.tex] [--engine pdflatex] [--no-preamble] [--clean] [--json]
//!     [--sandbox [--image texlive/texlive:latest]] [--timeout <seconds>]
//! velltex-cli bench   <project-dir> [--main main.tex] [--engine pdflatex] [--runs 5] [--edit <file>] [--out results.json]
//! ```
//!
//! `bench` compares, on the same machine and TeX Live:
//! * `latexmk`  — the pipeline Overleaf runs (latexmk -pdf -f, batchmode, synctex), cold and after an edit;
//! * `velltex` — VellTeX's orchestrator cold, after an edit, and after an edit with the cached preamble.

use velltex_core::tex::build::{self, CompileOptions, FmtJob};
use velltex_core::tex::distro::{self, tex_env, TexDistro};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: velltex-cli <compile|bench> <project-dir> [options]");
        eprintln!("       velltex-cli docx-import <file.docx> <new-project-dir> [--converter auto|pandoc|builtin]");
        eprintln!("       velltex-cli docx-export <project-dir> <out.docx> [--converter auto|pandoc|builtin]");
        std::process::exit(2);
    }
    // Word import/export (same code paths as the app).
    if args[1] == "docx-import" || args[1] == "docx-export" {
        let choice = velltex_core::docx::Converter::parse(&arg(&args, "--converter").unwrap_or_default());
        let pandoc = velltex_core::docx::find_pandoc(&arg(&args, "--pandoc").unwrap_or_default());
        let target = PathBuf::from(args.get(3).ok_or_else(|| anyhow::anyhow!("missing output path"))?);
        let t0 = Instant::now();
        let report = if args[1] == "docx-import" {
            let (engine, r) = velltex_core::docx::import_docx(Path::new(&args[2]), &target, choice, pandoc.as_deref())?;
            println!("engine: {engine}");
            r
        } else {
            let dir = std::fs::canonicalize(&args[2])?;
            let dir = PathBuf::from(velltex_core::util::strip_win_verbatim(&dir.to_string_lossy()));
            let meta = velltex_core::project::read_meta(&dir);
            let distro = distro::detect(None);
            velltex_core::docx::export_docx(&dir, &meta.main_file, &build::build_dir_for(&dir), &target, choice, pandoc.as_deref(), distro.as_ref())?
        };
        println!("converter: {} ({} ms)", report.converter, t0.elapsed().as_millis());
        for w in &report.warnings {
            println!("warning: {w}");
        }
        return Ok(());
    }
    let dir = std::fs::canonicalize(&args[2])?;
    let dir = PathBuf::from(velltex_core::util::strip_win_verbatim(&dir.to_string_lossy()));
    let tex_override = arg(&args, "--tex").map(PathBuf::from);
    // `--sandbox [--image <name>]`: compile in Docker, like the app does for projects it does not trust.
    let distro = if flag(&args, "--sandbox") {
        let image = arg(&args, "--image").unwrap_or_else(|| velltex_core::tex::sandbox::DEFAULT_IMAGE.into());
        let (status, distro) = velltex_core::tex::sandbox::detect(&image);
        distro.ok_or_else(|| anyhow::anyhow!("{} ({})", status.problem(), status.state))?
    } else {
        distro::detect(tex_override.as_deref()).ok_or_else(|| anyhow::anyhow!("no TeX distribution found"))?
    };
    let meta = velltex_core::project::read_meta(&dir);
    let mut opts = CompileOptions {
        main_file: arg(&args, "--main").unwrap_or(meta.main_file.clone()),
        engine: arg(&args, "--engine").unwrap_or(meta.engine.clone()),
        fast_preamble: !flag(&args, "--no-preamble"),
        clean: flag(&args, "--clean"),
        // Only for testing what the sandbox holds back.
        shell_escape: flag(&args, "--shell-escape") && flag(&args, "--sandbox"),
        timeout_secs: arg(&args, "--timeout").and_then(|s| s.parse().ok()).unwrap_or(300),
        ..Default::default()
    };
    match args[1].as_str() {
        "compile" => {
            let (r, fmt) = compile_once(&distro, &dir, &opts).await?;
            if flag(&args, "--json") {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                println!(
                    "{}: {} in {} ms ({} passes: {}) — {} errors, {} warnings, preamble cache: {}",
                    opts.main_file,
                    r.status,
                    r.duration_ms,
                    r.passes.len(),
                    r.passes.iter().map(|p| format!("{} {}ms", p.label, p.ms)).collect::<Vec<_>>().join(", "),
                    r.errors,
                    r.warnings,
                    r.preamble_cache
                );
                for e in r.entries.iter().filter(|e| matches!(e.level, vt_texlog::LogLevel::Error)).take(10) {
                    println!("  error: {}:{} {}", e.file.clone().unwrap_or_default(), e.line.unwrap_or(0), e.message);
                }
                if let Some(pdf) = &r.pdf {
                    println!("  pdf: {pdf}");
                }
            }
            if let Some(job) = fmt {
                let ms = build::build_preamble_format(job).await;
                eprintln!("  preamble format: {:?}", ms.map_err(|e| e.to_string()));
            }
            anyhow::ensure!(r.status == "success", "compile ended with status {}", r.status);
        }
        "bench" => {
            let runs: usize = arg(&args, "--runs").and_then(|s| s.parse().ok()).unwrap_or(5);
            let edit = arg(&args, "--edit").unwrap_or(opts.main_file.clone());
            opts.clean = false;
            let report = bench(&distro, &dir, &opts, runs, &edit).await?;
            let json = serde_json::to_string_pretty(&report)?;
            if let Some(out) = arg(&args, "--out") {
                std::fs::write(&out, &json)?;
            }
            println!("{}", report.markdown());
        }
        other => anyhow::bail!("unknown command {other}"),
    }
    Ok(())
}

async fn compile_once(distro: &TexDistro, dir: &Path, opts: &CompileOptions) -> anyhow::Result<(build::CompileResult, Option<FmtJob>)> {
    let (_tx, rx) = tokio::sync::watch::channel(false);
    let mut fmt = None;
    let r = build::compile(distro, dir, opts, rx, &|_| {}, &mut fmt).await?;
    Ok((r, fmt))
}

#[derive(Serialize)]
struct Scenario {
    name: String,
    runs_ms: Vec<u64>,
    median_ms: u64,
    min_ms: u64,
    passes: String,
}

#[derive(Serialize)]
struct Report {
    project: String,
    engine: String,
    tex: String,
    pages: Option<u32>,
    cpu: String,
    runs: usize,
    preamble_format_build_ms: Option<u64>,
    scenarios: Vec<Scenario>,
}

impl Report {
    fn markdown(&self) -> String {
        let mut s = format!(
            "### {} ({}, {} pages, {} runs, {})\n\n| Scenario | Median | Min | Passes |\n|---|---:|---:|---|\n",
            self.project,
            self.engine,
            self.pages.map(|p| p.to_string()).unwrap_or("?".into()),
            self.runs,
            self.tex
        );
        for sc in &self.scenarios {
            s.push_str(&format!(
                "| {} | {:.2} s | {:.2} s | {} |\n",
                sc.name,
                sc.median_ms as f64 / 1000.0,
                sc.min_ms as f64 / 1000.0,
                sc.passes
            ));
        }
        if let Some(ms) = self.preamble_format_build_ms {
            s.push_str(&format!("\nOne-off preamble format build (background): {:.2} s\n", ms as f64 / 1000.0));
        }
        s
    }
}

fn scenario(name: &str, mut runs: Vec<u64>, passes: String) -> Scenario {
    let raw = runs.clone();
    runs.sort();
    Scenario {
        name: name.into(),
        median_ms: runs.get(runs.len() / 2).copied().unwrap_or(0),
        min_ms: runs.first().copied().unwrap_or(0),
        runs_ms: raw,
        passes,
    }
}

/// Make a small, real text edit (a new sentence) so TeX output and possibly page breaks change.
fn apply_edit(path: &Path, original: &str, n: usize) -> anyhow::Result<()> {
    let marker = "\\end{document}";
    let sentence = format!("\nBenchmark edit number {n} adds a short sentence to this paragraph.\n");
    let text = if let Some(i) = original.rfind(marker) {
        format!("{}{}{}", &original[..i], sentence, &original[i..])
    } else {
        format!("{original}{sentence}")
    };
    std::fs::write(path, text)?;
    Ok(())
}

async fn run_latexmk(distro: &TexDistro, dir: &Path, opts: &CompileOptions, outdir: &Path) -> anyhow::Result<u64> {
    let exe = distro.require("latexmk")?;
    let engine_flag = match opts.engine.as_str() {
        "xelatex" => "-xelatex",
        "lualatex" => "-lualatex",
        _ => "-pdf",
    };
    let t = Instant::now();
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args([
        engine_flag,
        "-f",
        "-interaction=batchmode",
        "-synctex=1",
        &format!("-outdir={}", outdir.display()),
        &opts.main_file,
    ])
    .current_dir(dir)
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    for (k, v) in tex_env(distro) {
        cmd.env(k, v);
    }
    let _ = cmd.status().await?;
    Ok(t.elapsed().as_millis() as u64)
}

async fn bench(distro: &TexDistro, dir: &Path, opts: &CompileOptions, runs: usize, edit: &str) -> anyhow::Result<Report> {
    let edit_path = dir.join(edit);
    let original = std::fs::read_to_string(&edit_path)?;
    let lmk_out = velltex_core::util::local_dir().join("bench-latexmk").join(velltex_core::util::path_key(dir));
    let mut scenarios = Vec::new();
    let result = async {
        // ---- latexmk (Overleaf pipeline)
        let mut cold = Vec::new();
        for _ in 0..runs {
            let _ = std::fs::remove_dir_all(&lmk_out);
            std::fs::create_dir_all(&lmk_out)?;
            cold.push(run_latexmk(distro, dir, opts, &lmk_out).await?);
        }
        scenarios.push(scenario("latexmk (Overleaf pipeline) — cold", cold, "latexmk decides".into()));
        let mut inc = Vec::new();
        for i in 0..runs {
            apply_edit(&edit_path, &original, i)?;
            inc.push(run_latexmk(distro, dir, opts, &lmk_out).await?);
        }
        std::fs::write(&edit_path, &original)?;
        let _ = run_latexmk(distro, dir, opts, &lmk_out).await;
        scenarios.push(scenario("latexmk (Overleaf pipeline) — after an edit", inc, "latexmk decides".into()));

        // ---- VellTeX cold (no preamble cache, clean build dir)
        let mut o = opts.clone();
        o.fast_preamble = false;
        let mut cold = Vec::new();
        let mut cold_passes = String::new();
        let mut pages = None;
        for _ in 0..runs {
            o.clean = true;
            let (r, _) = compile_once(distro, dir, &o).await?;
            cold_passes = r.passes.iter().map(|p| p.tool.clone()).collect::<Vec<_>>().join("+");
            pages = r.page_count_hint.or(pages);
            if r.status == "failure" {
                anyhow::bail!("compile failed: {:?}", r.entries.iter().find(|e| matches!(e.level, vt_texlog::LogLevel::Error)).map(|e| e.message.clone()));
            }
            cold.push(r.duration_ms);
        }
        scenarios.push(scenario("VellTeX — cold (clean build)", cold, cold_passes));
        o.clean = false;
        // ---- VellTeX incremental, no preamble cache
        let mut inc = Vec::new();
        let mut passes = Vec::new();
        for i in 0..runs {
            apply_edit(&edit_path, &original, 100 + i)?;
            let (r, _) = compile_once(distro, dir, &o).await?;
            passes.push(r.passes.len().to_string());
            inc.push(r.duration_ms);
        }
        scenarios.push(scenario("VellTeX — after an edit", inc, format!("{} engine/tool runs", passes.join("/"))));
        // ---- VellTeX incremental with precompiled preamble
        let mut fmt_ms = None;
        if opts.engine == "pdflatex" && opts.fast_preamble {
            let mut o2 = opts.clone();
            o2.clean = false;
            std::fs::write(&edit_path, &original)?;
            let (_, job) = compile_once(distro, dir, &o2).await?;
            if let Some(job) = job {
                fmt_ms = build::build_preamble_format(job).await.ok();
            }
            let mut inc = Vec::new();
            let mut passes = Vec::new();
            let mut used = String::new();
            for i in 0..runs {
                apply_edit(&edit_path, &original, 200 + i)?;
                let (r, _) = compile_once(distro, dir, &o2).await?;
                used = r.preamble_cache.clone();
                passes.push(r.passes.len().to_string());
                inc.push(r.duration_ms);
            }
            scenarios.push(scenario(
                &format!("VellTeX — after an edit, cached preamble ({used})"),
                inc,
                format!("{} engine/tool runs", passes.join("/")),
            ));
        }
        Ok::<_, anyhow::Error>((pages, fmt_ms))
    }
    .await;
    std::fs::write(&edit_path, &original)?; // always restore the document
    let (pages, fmt_ms) = result?;
    Ok(Report {
        project: dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        engine: opts.engine.clone(),
        tex: distro.name.clone(),
        pages,
        cpu: std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default(),
        runs,
        preamble_format_build_ms: fmt_ms,
        scenarios,
    })
}
