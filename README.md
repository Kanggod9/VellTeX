<p align="center"><img src="logo.svg" width="96" alt="VellTeX logo"></p>

<h1 align="center">VellTeX</h1>

<p align="center">A fast, local, Overleaf-compatible LaTeX editor for Windows, macOS and Linux.<br>
Your own computer compiles, so there are no compile-time limits, and your documents never leave your machine.</p>

<p align="center">
  <a href="https://github.com/Kanggod9/VellTeX/releases/latest">Download</a> ·
  <a href="#features">Features</a> ·
  <a href="#live-collaboration-preview">Live collaboration</a> ·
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
* **Live collaboration** (preview): share a project with an invite link and edit it together in real time,
  peer to peer and end-to-end encrypted, with no account and no VellTeX server. Each computer compiles its
  own PDF. See [Live collaboration](#live-collaboration-preview).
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

You can reopen this at any time from **Help → Accessories** or **Settings → TeX distribution**.

### Compiling documents you don't trust (optional)

A LaTeX document is a program. TeX restricts what it may do, but documents from strangers are still safer in
a sandbox. With [Docker](https://docs.docker.com/get-started/get-docker/) installed, VellTeX can run TeX in a
container that has no network access, can read only the project and can write only to its build folder.

1. Open **Help → Accessories**. VellTeX detects Docker, or shows how to install it.
2. Download TeX Live for Docker there (about 3 GB, 10 GB on disk).
3. Choose what to compile in the sandbox: nothing (the default), projects not created in VellTeX, or
   everything. **Settings → This project** overrides this for one project. A shield above the PDF marks
   documents compiled in the sandbox.

If a project belongs in the sandbox and Docker isn't available, VellTeX doesn't compile it, rather than
compiling it unprotected. Without Docker nothing changes: everything compiles with your own TeX distribution.

**The sandbox has not been tested on macOS yet.** It has been tested with real containers on Windows and Linux.

The sandbox covers compiling only. Word import and export (Pandoc, Ghostscript) still run directly on your
computer, and a container is strong protection but not as strong as a separate computer.

## Live collaboration (preview)

Share a project with other VellTeX users and edit it together: every keystroke reaches the others in a
fraction of a second, and each computer keeps its own copy of the folder and compiles its own PDF.
Computers connect to each other directly; there is no account and no VellTeX server.

**Share a project.** Open it, click **Share** in the top bar, and under *Live collaboration* choose:

* **Your name**, as collaborators will see it.
* **Connection:** *Direct, with n0's public relay as fallback* works on almost any network. *Direct, with
  my own relay server as fallback* uses an [iroh relay](https://github.com/n0-computer/iroh) you run.
  *Direct only* uses no third party at all; it works on the same network, over a VPN such as Tailscale,
  or with port forwarding (each project keeps its UDP port, shown in the panel).
* **Sync mode:** *Everyone syncs with everyone* (the default; work goes on while the host is offline),
  *Through the host and co-hosts*, or *Through the host only*.

Then click **Start live sharing** and copy an **editor** or a **read-only** invite link. Send it
privately: anyone with the link can join. **Renew links** makes the links sent so far stop working,
if one may have reached the wrong person; members stay members.

**Join a project.** On the start screen choose **Join a shared project…** and paste the link. The project
goes into your Projects folder.

**Members.** The panel lists who is online and which file each one has open, and keeps an activity record
(who edited, added or deleted which file, and when).

* The **host** shares the project, picks the sync mode and the connection, and can make any member a
  **co-host**. A co-host keeps the project reachable like the host does; the host decides, per co-host,
  whether they can invite, remove members, or manage read-only members.
* **Editors** edit. **Read-only** members can read, copy and compile; the host decides whether they see
  the member list and the activity record.
* **Removing** someone disconnects them and changes the project's key, so nothing sent afterwards is
  readable to them, and their VellTeX refuses the project from then on. The host can also have their copy
  in their Projects folder deleted. A removed person can come back only through a new invite link, as a
  new member.
* **Stop sharing** (host) ends the project for everyone; **Leave** (member) takes you off the list.
  Everyone keeps their copy of the files as an ordinary project.

**Working offline.** Edits made while VellTeX was closed, or without a connection, merge with everyone
else's when you reopen the project. Files you deleted while VellTeX was closed are not deleted for
everyone straight away: VellTeX asks whether to restore them or delete them for everyone. Files saved by
other programs (another editor, a script) are shared too.

**Security.** Connections are end-to-end encrypted (QUIC and TLS 1.3, with a post-quantum key exchange,
plus a key of the project's own), and a relay only forwards encrypted traffic. Each project has its own
identity on each computer, so your projects can't be linked to each other. Shell-escape stays off in
shared projects, so a collaborator's file can't run programs on your computer.

**Good to know**

* The first time you share or join, Windows (and macOS, if its firewall is on) may ask whether VellTeX
  may accept incoming connections. If you don't allow it, collaborators may not reach this computer
  directly; with *Direct only* they may not connect at all.
* Everyone should use the same VellTeX version: versions with a different collaboration format can't
  connect to each other.
* File names that differ only in letter case or accents (`Intro.tex` and `intro.tex`) are one file on
  Windows and macOS: only one of them is shared, and VellTeX shows which one isn't.
* Removal is enforced by VellTeX itself. A copy someone made outside VellTeX before they were removed
  stays with them, and someone who hasn't yet learned of their removal (they were offline) can still sync
  with a member who hasn't either, until one of them reaches someone with the newer member list.
* With *Direct only*, a member whose IP address changed (another network) is found again only through
  another member who is online.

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

Tests: `cd src-tauri && cargo test --workspace` (about 360 tests; those that compile LaTeX or call Pandoc are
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
src-tauri/src/            Rust app: build orchestrator (tex/), projects, history, Git, cloud, Word, AI, setup,
                          live collaboration (collab/)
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
GitHub for the newest VellTeX release (it can be turned off in Settings → Updates). A shared project
connects to your collaborators' computers, directly or through the relay you chose (which only forwards
encrypted traffic).

## Known limitations

* Live collaboration is a preview, and there are no track changes or comments yet. Git and shared cloud
  folders remain available.
* Visual mode is a rich *view* of the LaTeX source, not a full WYSIWYG editor.
* The precompiled preamble speeds up pdfLaTeX only.
* Word conversion cannot carry over everything (e.g. TikZ drawings, some complex layouts); VellTeX lists
  what it could not convert.

## License

VellTeX is released under the [MIT License](LICENSE). It uses, among others, Tauri, React, CodeMirror,
pdf.js, KaTeX and Harper (see their licenses). TeX Live and Pandoc are separate programs under their own
licenses; they are not bundled with VellTeX and are downloaded from their official sources if you choose
to install them. VellTeX is not affiliated with Overleaf.
