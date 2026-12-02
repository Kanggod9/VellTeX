#!/usr/bin/env bash
# Runs the compile benchmark: Overleaf's pipeline (latexmk on the same TeX Live) vs VellTeX.
#   bash bench/run-bench.sh [runs]
# Results: bench/results/<doc>.json and bench/results/summary.md
set -euo pipefail
cd "$(dirname "$0")/.."
RUNS="${1:-3}"
CLI=src-tauri/target/release/velltex-cli.exe
[ -x "$CLI" ] || (cd src-tauri && cargo build --release --bin velltex-cli)
node bench/make-corpus.mjs >/dev/null
rm -rf bench/corpus/progress-report
cp -r templates/progress-report bench/corpus/progress-report
rm -f bench/corpus/progress-report/template.json
mkdir -p bench/results
OUT=bench/results/summary.md
{
  echo "# Compile benchmark — $(date -u +%Y-%m-%dT%H:%MZ)"
  echo
  echo "Machine: ${PROCESSOR_IDENTIFIER:-unknown CPU}, $(nproc 2>/dev/null || echo '?') logical CPUs. Runs per scenario: $RUNS (median shown)."
  echo
} > "$OUT"
run() { # doc engine editfile
  echo ">> $1"
  "$CLI" bench "bench/corpus/$1" --engine "$2" --runs "$RUNS" --edit "$3" --out "bench/results/$1.json" >> "$OUT"
  echo >> "$OUT"
}
run progress-report pdflatex chapters/methodology.tex
run thesis60 pdflatex chapters/chapter03.tex
run tikzheavy pdflatex main.tex
run article pdflatex main.tex
run beamer pdflatex main.tex
echo "done → $OUT"
