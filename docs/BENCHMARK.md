# VellTeX vs Overleaf: benchmark

This report has three parts:

1. **Compile speed.** Overleaf compiles with TeX Live + `latexmk` on its servers. To compare like for like,
   the *same* TeX Live 2026 runs Overleaf's pipeline (`latexmk -pdf -f -interaction=batchmode -synctex=1`)
   and VellTeX's orchestrator on the same PC and the same documents.
2. **Editor responsiveness.** Measured latencies of the things that run while you type.
3. **Limits and features.** Overleaf's plans versus VellTeX.

Reproduce: `bash bench/run-bench.sh 3` (results in `bench/results/`). Machine: Intel Core Ultra 9 285K
(24 cores), 64 GB RAM, Windows 11, TeX Live 2026.

## 1. Compile speed

Median of 3 runs each. *Cold* = empty build directory (first compile of a project). *After an edit* = one
sentence added to a chapter, the most common case while writing; this is what auto-compile does.

| Document | Pages | Overleaf pipeline (latexmk) cold | **VellTeX cold** | Overleaf pipeline after an edit | **VellTeX after an edit** | Speed-up after an edit |
|---|---:|---:|---:|---:|---:|---:|
| PhD progress report (template; biblatex + biber, TikZ, pgfgantt) | 17 | 8.98 s | **8.03 s** | 2.44 s | **1.17 s** | **2.1×** |
| 60-page thesis (18 pgfplots figures, 120 equations, natbib) | 60 | 15.30 s | **12.67 s** | 5.19 s | **3.49 s** | **1.5×** |
| TikZ stress test (40 pgfplots figures) | 21 | 12.08 s | **11.67 s** | 6.23 s | **5.40 s** | 1.15× |
| Article (biblatex + biber) | 2 | 4.98 s | **4.17 s** | 1.52 s | **0.65 s** | **2.3×** |
| Beamer talk (biblatex + biber) | 20 | 6.95 s | **6.00 s** | 2.20 s | **1.00 s** | **2.2×** |

Where the time goes after an edit:

* **latexmk** (Perl) starts, checks file hashes, then runs pdfLaTeX, which reloads the whole preamble every time.
* **VellTeX** without the preamble cache runs one pdfLaTeX pass directly, which removes the latexmk overhead
  (0.5–1.2 s faster).
* **VellTeX with the cached preamble** also skips loading the preamble (`\usepackage`s are restored from a
  format file): another 36–39 % for the progress report, article and beamer talk, 13 % for the thesis.
* For TikZ-heavy documents the time is spent drawing the figures, which no build tool can avoid. A future
  improvement would be caching the figures themselves (the `memoize` package / TikZ externalization).

Cold builds are 3–17 % faster because VellTeX decides on reruns from content hashes and runs BibTeX/Biber
only when needed. Full per-scenario output: [`bench/results/summary.md`](../bench/results/summary.md), raw
JSON in `bench/results/*.json`.


### What the numbers mean for Overleaf

* Overleaf runs `latexmk`, so the **latexmk rows are a lower bound for Overleaf's compute time**. On top of
  that, Overleaf adds network upload and download, queueing on shared servers, and PDF transfer to the browser.
* The **free plan stops any compile that takes more than 10 seconds** (240 s on paid plans) [1].
  The 60-page thesis and the TikZ-heavy document need more than 10 s for a cold build even on this fast desktop
  CPU, and Overleaf's shared servers are typically slower, so on the free plan they would time out. VellTeX
  has no timeout by default (configurable, default 300 s).
* After an edit, VellTeX usually needs **one engine pass**. It reruns only when aux files change by content,
  runs BibTeX/Biber only when citations change, and loads the preamble from a cached format.

## 2. Editor responsiveness (measured)

| Operation | Time | Notes |
|---|---:|---|
| Spelling + grammar + structure check, 3 000-line chapter, after an edit | 4–12 ms (22 ms worst) | per-paragraph cache; offline Harper |
| Same, first check of the file (cold) | 175–230 ms | parallel; once per file |
| Structure checks only | ≈1.2 ms | |
| Parse a 5 MB TeX log | 32 ms | |
| Load SyncTeX of an 85-page document | 7 ms | 507 KB .synctex.gz |
| Word count, 85-page report | 5 ms | matches `texcount -inc` |
| Math preview while typing | instant | KaTeX in the editor, no compile needed |
| Precompiled preamble build (one-off, background) | ≈1 s | rebuilt only when the preamble changes |
| Memory, app + its WebView2 processes, 17-page PDF open | 480 MB private (737 MB working set) | about 150 MB of it is the offline grammar checker |

VellTeX runs these checks locally, so they work offline and need no server round trip.

## 3. Limits and features

| | Overleaf Free | Overleaf paid (Standard/Pro) | **VellTeX** |
|---|---|---|---|
| Compile timeout | **10 s** [1] | 240 s [1] | none by default (configurable) |
| Compile servers | shared, queued | faster, priority | your own CPU, no queue |
| Works offline | no | no | **yes** (AI and paper search need internet) |
| Collaborators | 1 [2] | 10 / unlimited [1] | unlimited (Git / cloud folders) |
| Real-time co-editing | yes | yes | no (Git / cloud sync instead) |
| Project history | 24 h [2] | full | **full, local, labelled versions, diff and restore** |
| Track changes | no [1] | yes | no |
| Git integration / GitHub sync | no [1] | yes | **yes** (any remote; publish to GitHub) |
| Dropbox sync | no [1] | yes | **any sync folder**: OneDrive, Google Drive, Dropbox, iCloud, Box |
| Files per project | 2000 [1] | 2000 | unlimited (compatibility check warns above Overleaf's limit) |
| Upload size per file | 50 MB [1] | 50 MB | unlimited |
| TeX distribution | TeX Live (yearly image) | same | TeX Live 2026 full, updatable with `tlmgr`; MiKTeX supported |
| Missing packages | full TeX Live preinstalled; extra `.sty` by upload | same | full TeX Live + one-click install; import any `.sty/.cls/.zip/.ins` |
| Grammar check | spelling built in; grammar via the Writefull add-on | same | **built in, offline** (Harper) |
| LaTeX structure lint while typing | basic syntax check | basic | **19 rules with quick fixes** |
| Error explanations | human-readable hints for common errors | same | **139 rule-based hints** (command→package table, typo detection) + AI explain & fix |
| AI assistant | basic, no assistant [1] | plan dependent | Claude (your API key) or local Ollama |
| Citation search → BibTeX | no (Mendeley/Zotero import on paid) | reference-manager sync | Crossref + arXiv search, one click to `.bib` + `\cite` |
| SyncTeX both ways | yes | yes | yes |
| Templates | gallery (online) | same | 22 built in + import any Overleaf gallery zip + save your own |
| Visual editor | yes (full) | yes | rich view (headings, emphasis, math, citations) |
| Price | free | ≈ $16–45 / month | free, local |

Sources:
[1] Overleaf plan limits, <https://docs.overleaf.com/getting-started/free-and-premium-plans/plan-limits> (read 1 Dec 2026).
[2] Overleaf plans page and third-party summaries (<https://www.overleaf.com/plans>, <https://aldine.dev/overleaf-compile-timeout/>);
the free plan's 10-second timeout has applied since Sept 2025.

## Not measured

Live Overleaf compile times were not measured. That would require uploading the benchmark documents to your
Overleaf account. The latexmk rows run Overleaf's exact pipeline locally, which excludes Overleaf's network
and queueing overhead, so they favour Overleaf.
