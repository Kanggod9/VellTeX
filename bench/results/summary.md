# Compile benchmark — 2026-12-01T00:50Z

Machine: Intel64 Family 6 Model 198 Stepping 2, GenuineIntel, 24 logical CPUs. Runs per scenario: 3 (median shown).

### progress-report (pdflatex, 17 pages, 3 runs, TeX Live 2026)

| Scenario | Median | Min | Passes |
|---|---:|---:|---|
| latexmk (Overleaf pipeline) — cold | 8.98 s | 8.92 s | latexmk decides |
| latexmk (Overleaf pipeline) — after an edit | 2.44 s | 2.42 s | latexmk decides |
| VellTeX — cold (clean build) | 8.03 s | 8.03 s | pdflatex+biber+pdflatex+biber+pdflatex |
| VellTeX — after an edit | 1.90 s | 1.89 s | 1/1/1 engine/tool runs |
| VellTeX — after an edit, cached preamble (used) | 1.17 s | 1.15 s | 1/1/1 engine/tool runs |

One-off preamble format build (background): 1.28 s


### thesis60 (pdflatex, 60 pages, 3 runs, TeX Live 2026)

| Scenario | Median | Min | Passes |
|---|---:|---:|---|
| latexmk (Overleaf pipeline) — cold | 15.30 s | 15.20 s | latexmk decides |
| latexmk (Overleaf pipeline) — after an edit | 5.19 s | 5.06 s | latexmk decides |
| VellTeX — cold (clean build) | 12.67 s | 12.42 s | pdflatex+bibtex+pdflatex+pdflatex |
| VellTeX — after an edit | 4.00 s | 3.98 s | 1/1/1 engine/tool runs |
| VellTeX — after an edit, cached preamble (used) | 3.49 s | 3.46 s | 1/1/1 engine/tool runs |

One-off preamble format build (background): 1.00 s


### tikzheavy (pdflatex, 21 pages, 3 runs, TeX Live 2026)

| Scenario | Median | Min | Passes |
|---|---:|---:|---|
| latexmk (Overleaf pipeline) — cold | 12.08 s | 11.82 s | latexmk decides |
| latexmk (Overleaf pipeline) — after an edit | 6.23 s | 6.15 s | latexmk decides |
| VellTeX — cold (clean build) | 11.67 s | 11.12 s | pdflatex+pdflatex |
| VellTeX — after an edit | 5.60 s | 5.49 s | 2/1/1 engine/tool runs |
| VellTeX — after an edit, cached preamble (used) | 5.40 s | 5.29 s | 2/1/1 engine/tool runs |

One-off preamble format build (background): 0.70 s


### article (pdflatex, 2 pages, 3 runs, TeX Live 2026)

| Scenario | Median | Min | Passes |
|---|---:|---:|---|
| latexmk (Overleaf pipeline) — cold | 4.98 s | 4.95 s | latexmk decides |
| latexmk (Overleaf pipeline) — after an edit | 1.52 s | 1.47 s | latexmk decides |
| VellTeX — cold (clean build) | 4.17 s | 4.16 s | pdflatex+biber+pdflatex+pdflatex |
| VellTeX — after an edit | 1.01 s | 0.99 s | 1/1/1 engine/tool runs |
| VellTeX — after an edit, cached preamble (used) | 0.65 s | 0.64 s | 1/1/1 engine/tool runs |

One-off preamble format build (background): 0.83 s


### beamer (pdflatex, 20 pages, 3 runs, TeX Live 2026)

| Scenario | Median | Min | Passes |
|---|---:|---:|---|
| latexmk (Overleaf pipeline) — cold | 6.95 s | 6.90 s | latexmk decides |
| latexmk (Overleaf pipeline) — after an edit | 2.20 s | 2.16 s | latexmk decides |
| VellTeX — cold (clean build) | 6.00 s | 6.00 s | pdflatex+biber+pdflatex+pdflatex |
| VellTeX — after an edit | 1.65 s | 1.61 s | 2/1/1 engine/tool runs |
| VellTeX — after an edit, cached preamble (used) | 1.00 s | 0.98 s | 2/1/1 engine/tool runs |

One-off preamble format build (background): 1.20 s


