<p align="center"><img src="logo.svg" width="96" alt="VellTeX logo"></p>

<h1 align="center">VellTeX</h1>

<p align="center">A fast, local, Overleaf-compatible LaTeX editor for Windows, macOS and Linux.<br>
Your own computer compiles, so there are no compile-time limits, and your documents never leave your machine.</p>

<p align="center">
  <a href="https://github.com/Kanggod9/VellTeX/releases/latest">Download</a> ·
  <a href="#features">Features</a> ·
  <a href="#building-from-source">Build from source</a> ·
  <a href="docs/BENCHMARK.md">Benchmark</a>
</p>

![VellTeX: editor with live PDF](docs/screenshots/editor.png)

## Features

**Writing**
* Overleaf-style layout: file tree and outline, multi-tab editor, live PDF with **SyncTeX in both directions**
  (double-click a word in the PDF to select that word in the source; jump from the cursor to the PDF).
* CodeMirror 6 editor with LaTeX autocomplete (commands, environments, `\ref`/`\cite` keys), snippets,
  find & replace, project-wide search & replace, symbol palette, table and figure dialogs, Vim keys,
  light and dark themes.
* **Instant checks while you type**, fully offline: spelling and grammar (Harper, tuned for academic writing:
  built-in scientific vocabulary, abbreviations and units, US + UK spellings, and the names in your
  bibliography) plus LaTeX structure rules (unbalanced braces/environments, unclosed math, `&`/`_`/`^`
  outside math, quotes, `~\ref`, duplicate labels…) with one-click fixes.
* Instant math preview (KaTeX) while the cursor is in math, and a Visual mode that renders headings, emphasis,
  math and citations in place.
* Interface in 18 languages: English, 简体中文, 日本語, 한국어, Français, Deutsch, Español, Português, Русский,
  Italiano, Čeština, Svenska, Türkçe, Norsk, Dansk, Nederlands, Polski and Suomi. It follows your system
  language; change it in **Settings → General → Interface language**.

**Compiling**
* Uses your local TeX Live, MacTeX or MiKTeX: pdfLaTeX, XeLaTeX, LuaLaTeX, LaTeX→DVI, BibTeX, Biber,
  makeindex and makeglossaries.
* **Auto-compile** after a pause in typing, with Overleaf's *Stop on first error* / *Try to compile despite
  errors* modes and a fast draft mode.
* A Rust build orchestrator replaces latexmk: persistent out-of-tree builds, content-hash rerun detection,
  bibliography and index tools that run only when needed, and a **precompiled preamble** for pdfLaTeX.
  After an edit it recompiles **1.15–2.3× faster than Overleaf's latexmk pipeline** on the same machine
  ([benchmark](docs/BENCHMARK.md)).
* Clear logs: errors, warnings and bad boxes grouped and linked to `file:line`, with **139 rules that explain
  the problem and the fix**. Missing packages can be installed in one click.

**Projects and collaboration**
* Projects are plain folders. **Import Overleaf zips** (publisher templates with their own `.cls` files
  work), export them back, and run an **Overleaf compatibility check** before uploading.
* 22 built-in templates (IEEE, ACM, Springer LNCS, Elsevier, REVTeX, AMS, thesis, PhD progress report, beamer,
  poster, CV, letters, homework, lecture notes, book, Chinese (ctex), TikZ…), and you can save any project
  as your own template.
* **Git panel** (commit, pull, push, conflict resolution, publish to GitHub) and support for cloud folders
  (OneDrive, Google Drive, Dropbox, iCloud, Box): changed files reload automatically, and you are warned
  when someone else has the project open.
* **Local version history** of every file, with labels, diffs and restore.

**Word, references and AI**
* **Word (.docx) import and export.** Word equations become LaTeX math and back. Export fills in
  cross-reference numbers from the last compile and formats citations from your `.bib` files. Uses
  [Pandoc](https://pandoc.org) when available, otherwise a built-in converter.
* **Paper search** (Crossref and arXiv) → BibTeX → `\cite` in a few clicks.
* **AI assistant** (optional): Anthropic Claude, Google Gemini, or a local model through Ollama. It can
  explain an error and **apply the fix**, or improve grammar and tone, shorten text, or turn text into a
  table or equation. API keys are stored in your system's keychain.
* **Control by AI agents** (optional, local): Claude Code, Codex, Cursor, Gemini CLI, VS Code Copilot and other
  MCP clients can open projects, edit (as undoable changes), compile, read errors and look at the PDF in your
  VellTeX window; agents without MCP use the `velltex agent` CLI or a local HTTP API. Set it up in
  **Settings → AI agents** — see [agent/README.md](agent/README.md).

## Download

Get the latest version from the [Releases page](https://github.com/Kanggod9/VellTeX/releases/latest):

| System | File |
|---|---|
| Windows 10/11 (x64) | `VellTeX_<version>_x64-setup.exe` (no admin needed), `.msi`, or the portable `.zip` |
| macOS, Apple silicon | `VellTeX_<version>_aarch64.dmg` |
| macOS, Intel | `VellTeX_<version>_x64.dmg` |
| Linux (x64) | `.AppImage` (any distribution), `.deb` (Debian/Ubuntu), `.rpm` (Fedora/openSUSE) |

The builds are not code-signed yet:

* **Windows:** if SmartScreen warns, choose *More info → Run anyway*.
* **macOS:** if macOS says the app "is damaged" or "cannot be opened", move it to *Applications* and run
  `xattr -dr com.apple.quarantine /Applications/VellTeX.app` in Terminal, or right-click the app → *Open*.
* **Linux AppImage:** make it executable first with `chmod +x VellTeX_*.AppImage`.

### Updates

VellTeX updates itself: it looks for a new release when it starts and once a day, and **Settings →
Updates** shows what's new, downloads the update and installs it with a restart (your open files are
saved first). Every download must carry the VellTeX release signature or it is discarded. This works
for every download above, including the portable zip. Turn the automatic check off in the same place.
Versions 0.1.5 and older don't have this yet: install a newer version by hand once.

### First start

VellTeX needs a TeX distribution to compile. On first start it looks for one, and for Pandoc (optional, for
the best Word conversion), and if they are missing it offers:

* **One-click install** of TeX Live (a compact installation, or the full one) and of Pandoc, into your user
  folder, with no administrator rights. Packages missing later are installed on demand.
* **Manual instructions** for your system, e.g. [MacTeX](https://tug.org/mactex/) on macOS,
  `sudo apt install texlive-full` on Debian/Ubuntu, or the [TeX Live installer](https://tug.org/texlive/).

You can reopen this at any time from **Help → Set up TeX Live and Pandoc** or **Settings → TeX distribution**.

## Building from source

Requirements: [Node.js](https://nodejs.org) 22 or newer, [Rust](https://rustup.rs) (stable), and the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your system. On Debian/Ubuntu:

```sh
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev \
  libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev pkg-config
```

Then:

```sh
npm ci
npm run tauri dev       # run with hot reload
npm run tauri build -- --no-sign   # build the installers for your system (in src-tauri/target/release/bundle)
```

(`--no-sign` skips the update signatures, which need the release key; see
[docs/RELEASING.md](docs/RELEASING.md).)

Tests: `cd src-tauri && cargo test --workspace` (about 250 tests; those that compile LaTeX or call Pandoc are
skipped when those tools are not installed) and `npx tsc --noEmit` for the frontend.

Command-line tool (same code as the app):

```sh
velltex-cli compile <project-folder> [--engine pdflatex] [--json]
velltex-cli bench   <project-folder> --runs 3          # VellTeX vs latexmk on this machine
velltex-cli docx-import <file.docx> <new-folder>       # Word → LaTeX
velltex-cli docx-export <project-folder> <out.docx>    # LaTeX → Word
```

### Running the checks

`npm run check` runs strict TypeScript checks, frontend regressions, the production build, Rust Clippy correctness and suspicious-code checks, and the Rust workspace tests. The native checks require the desktop build dependencies listed above. `npm test` runs the frontend tests with mocked desktop IPC.

With full TeX Live on PATH, `npm run test:templates` compiles each bundled template, runs its declared bibliography tool, and checks the final PDF and references. Set `TEX_BIN` to use a portable TeX installation. `npm run test:cli` builds the debug CLI and checks its JSON output and exit codes for both valid and invalid LaTeX. The desktop end-to-end test in `agent/test/e2e.mjs` exercises a running app through the agent interface. CI runs it on Linux and macOS.

### Repository layout

```
src/                      React + TypeScript UI (editor/, pdf/, components/, data/)
src-tauri/src/            Rust app: build orchestrator (tex/), projects, history, Git, cloud, Word, AI, setup
src-tauri/crates/texlog   TeX log parser, error hints, SyncTeX, word count
src-tauri/crates/lint     instant spelling, grammar and LaTeX checks
src-tauri/crates/docx     built-in Word (.docx) ↔ LaTeX converter
templates/                built-in project templates
bench/                    benchmark corpus generator and runner
docs/                     ARCHITECTURE.md, BENCHMARK.md, RELEASING.md (releases and in-app updates)
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design.

## Privacy

Everything runs locally and there is no telemetry. VellTeX only goes online when you ask it to: AI requests
go to the provider you configured, paper search to Crossref and arXiv, package installs to CTAN, and the
one-click setup downloads TeX Live from CTAN and Pandoc from its GitHub releases. The update check asks
GitHub for the newest VellTeX release (it can be turned off in Settings → Updates).

## Known limitations

* No real-time co-editing or track changes; collaborate through Git or a shared cloud folder.
* Visual mode is a rich *view* of the LaTeX source, not a full WYSIWYG editor.
* The precompiled preamble speeds up pdfLaTeX only.
* Word conversion cannot carry over everything (e.g. TikZ drawings, some complex layouts); VellTeX lists
  what it could not convert.

## License

VellTeX is released under the [MIT License](LICENSE). It uses, among others, Tauri, React, CodeMirror,
pdf.js, KaTeX and Harper (see their licenses). TeX Live and Pandoc are separate programs under their own
licenses; they are not bundled with VellTeX and are downloaded from their official sources if you choose
to install them. VellTeX is not affiliated with Overleaf.
