# VellTeX — Architecture & Interface Contracts

VellTeX is a local, Overleaf-compatible LaTeX editor.

* **Shell:** Tauri 2 (WebView2 on Windows, WKWebView on macOS, WebKitGTK on Linux). Rust backend, React +
  TypeScript + CodeMirror 6 + pdf.js frontend.
* **TeX core:** the user's TeX distribution (TeX Live, MacTeX, TinyTeX, MiKTeX or distribution packages), or a
  TeX Live installed by the built-in setup (by default into the app's data folder; the user may choose
  another folder, and the setting `tex.binDir` then points at it). A portable `texlive/` folder next to
  the executable (or in the repository, for development) is also detected.
* **Toolchain:** stable Rust and Node 22+. Always spawn external programs by **absolute path** (Windows can be
  configured with `NoDefaultCurrentDirectoryInExePath`, and macOS GUI apps do not inherit the shell `PATH`).

## Repository layout

```
/                      package.json, vite.config.ts, index.html
/src                   frontend (React/TS)
/src/data              static frontend data (completions, symbols)
/src-tauri             Tauri app crate `velltex` (workspace root)
/src-tauri/crates/texlog   crate `vt-texlog`  (log parser, hints, SyncTeX, word count)
/src-tauri/crates/lint     crate `vt-lint`    (instant structure/spelling/grammar lint)
/src-tauri/crates/docx     crate `vt-docx`    (built-in Word .docx <-> LaTeX converter)
/templates/<id>/       built-in project templates (template.json + files)
/agent                 AI-agent interface: tool catalogue, crate `vt-agent` (MCP server, CLI, in-app API), webview handlers (see agent/README.md)
/bench                 benchmark corpus, scripts, results
/docs                  documentation (SANDBOX.md: local and Docker compiles; RELEASING.md: releases, the update key, in-app updates)
/texlive               optional portable TeX Live for development (git-ignored)
```

Workspace crates are pure Rust libraries with **no Tauri dependency**, so they build and test fast:
`cargo test -p vt-texlog` / `cargo test -p vt-lint` / `cargo test -p vt-docx` (from `src-tauri/`). When
working in parallel, set a private target dir to avoid cargo lock contention, e.g. `CARGO_TARGET_DIR=target-texlog`.

All structs sent to the frontend derive `serde::Serialize` with `#[serde(rename_all = "camelCase")]`.

---

## Crate `vt-texlog`

### Compiler invocation assumptions (made by the build orchestrator)

* Engines run with `-interaction=nonstopmode -file-line-error -synctex=1 -output-directory=<builddir>`,
  with the current directory set to the **project root**.
* The environment sets `max_print_line=10000`, `error_line=254`, `half_error_line=238`, so log lines are
  normally *not* wrapped at 79 characters. The parser must still tolerate wrapped logs (logs from other tools,
  or MiKTeX ignoring the variables).
* File paths in the log are usually relative to the project root (`./main.tex`, `./chapters/ch1.tex`) or
  absolute for distribution files (`C:/texlive/2026/texmf-dist/tex/latex/...`).

### `logparse` module

```rust
pub enum LogLevel { Error, Warning, Typesetting, Info }      // serde: lowercase strings

pub struct Hint {
    pub title: String,          // short human title, e.g. "Undefined control sequence"
    pub explanation: String,    // what it means, plain language (1-3 sentences)
    pub suggestions: Vec<String>, // concrete fixes, most likely first
    pub url: Option<String>,    // optional doc link (e.g. Overleaf/LaTeX wikibook page)
}

pub struct LogEntry {
    pub level: LogLevel,
    pub message: String,           // one-line cleaned message
    pub content: String,           // full raw block incl. context lines ("l.12 ...")
    pub file: Option<String>,      // project-relative path with forward slashes ("chapters/ch1.tex")
                                   // when the file is inside the project; otherwise as printed
    pub line: Option<u32>,         // 1-based
    pub source: String,            // "latex" | "bibtex" | "biber" | "makeindex"
    pub package: Option<String>,   // package/class that issued it, if any
    pub missing_file: Option<String>, // "foo.sty" for "File `foo.sty' not found" (drives package install)
    pub hint: Option<Hint>,
}

pub struct LogSummary {
    pub entries: Vec<LogEntry>,
    pub errors: usize, pub warnings: usize, pub typesetting: usize,
    pub rerun_needed: bool,        // "Rerun to get cross-references right", "Label(s) may have changed", rerunfilecheck, etc.
    pub undefined_references: bool,
    pub undefined_citations: bool,
    pub missing_bbl: bool,         // "No file main.bbl" / biblatex "Please (re)run Biber"
    pub wants_biber: bool,         // biblatex asked for biber
    pub wants_bibtex: bool,        // \bibdata present / biblatex asked for bibtex
    pub fatal: bool,               // "Emergency stop", "==> Fatal error occurred", no PDF produced
}

pub fn parse_latex_log(log: &str, project_root: &std::path::Path) -> LogSummary;
pub fn parse_bibtex_log(blg: &str, project_root: &std::path::Path) -> Vec<LogEntry>; // handles BibTeX AND biber .blg
```

Typesetting = overfull/underfull boxes. Duplicate entries (same level+file+line+message) are collapsed.
Errors keep TeX's context lines (`l.<n> <text before error>` / `<text after>`) in `content`.

### `hints` module

```rust
pub fn hint_for(entry: &LogEntry) -> Option<Hint>;
```
A rule-based knowledge base of at least 60 common LaTeX/BibTeX/biber errors and warnings
(undefined control sequence, missing $, runaway argument, file not found, undefined reference/citation,
overfull hbox, missing \item, extra alignment tab, misplaced &, font shape undefined, fontspec needs
XeLaTeX/LuaLaTeX, unicode char not set up for pdfLaTeX, too many unprocessed floats, \begin{document}
ended by \end{...}, option clash, Dimension too large, TeX capacity exceeded, biber/bibtex errors, etc.).
Hints should use the concrete details of the entry (e.g. name the undefined command and, if it is a
well-known command, the package that defines it: `\includegraphics` → `graphicx`, `\url` → `url`/`hyperref`,
`\SI` → `siunitx`, `\mathbb` → `amssymb`, `\toprule` → `booktabs`, `\cite`-style commands → bibliography
setup, `\autoref` → `hyperref`, `\citep` → `natbib`, `\textcolor` → `xcolor`, `\multirow` → `multirow`, ...).
`parse_latex_log`/`parse_bibtex_log` call `hint_for` for every entry.

### `synctex` module

```rust
pub struct PdfRect { pub page: u32, pub x: f64, pub y: f64, pub w: f64, pub h: f64 }
    // PDF big points (1/72 in), origin at the page's TOP-LEFT, y grows downward, (x,y) = top-left corner
pub struct SourceLocation { pub file: std::path::PathBuf, pub line: u32, pub column: Option<u32> }
    // file is absolute and normalized (forward or back slashes OK, no "./" segments)

pub struct SyncTex { /* parsed, indexed */ }
impl SyncTex {
    pub fn load(synctex_path: &Path, base_dir: &Path) -> anyhow::Result<SyncTex>; // .synctex.gz or .synctex;
        // relative Input: paths resolve against base_dir (the project root = TeX's cwd)
    pub fn forward(&self, file: &Path, line: u32) -> Vec<PdfRect>;
        // exact line, else nearest following line in that file (then nearest preceding);
        // returns boxes on the first page that has matches (merge adjacent boxes on the same line)
    pub fn inverse(&self, page: u32, x: f64, y: f64) -> Option<SourceLocation>;
        // smallest enclosing hbox, else nearest record on that page
}
```
File matching in `forward` must be case-insensitive on Windows and normalize separators.
Performance target: load a 60-page thesis synctex (~1-3 MB gz) in < 100 ms in release builds.

### `wordcount` module

```rust
pub struct SectionCount { pub title: String, pub level: u8, pub words: u32 }
pub struct WordCount {
    pub words: u32,            // words in running text (texcount "words in text")
    pub header_words: u32,     // words in section titles
    pub caption_words: u32,    // words in float captions
    pub headers: u32, pub floats: u32,
    pub math_inline: u32, pub math_display: u32,
    pub characters: u32,       // characters in counted text (no spaces)
    pub sections: Vec<SectionCount>,
    pub files: Vec<String>,    // files that were counted (project-relative)
}
pub fn count_project(root: &Path, main_file: &Path) -> anyhow::Result<WordCount>;
    // follows \input, \include, \subfile, \import/\subimport recursively (cycle-safe, .tex optional)
pub fn count_text(text: &str) -> WordCount;
```
Ignore comments, preamble, math, command names, environment names, `\label/\ref/\cite` arguments,
`verbatim`/`lstlisting`/`minted`/`comment` environments. Count text inside `\textbf{...}`, `\emph{...}` etc.

---

## Crate `vt-lint`

Runs on every keystroke (debounced ~250 ms) for the open file, so it must be **fast**
(< 30 ms for a 3 000-line file in release builds, excluding one-time dictionary loading).

```rust
pub struct LintOptions {
    pub structure: bool,       // LaTeX syntax/style checks
    pub spelling: bool,
    pub grammar: bool,
    pub dialect: String,       // "en" (US + UK spellings, default) | "en-US" | "en-GB" | "en-CA" | "en-AU"
    pub user_words: Vec<String>,   // user + project dictionary (case-sensitive exact, plus lowercase match)
    pub disabled_rules: Vec<String>,
}
pub struct WordSet { /* words accepted as spelled */ }   // WordSet::new(iter)
pub enum BibSource { BibTeX, LaTeX }
pub fn bibliography_words(text: &str, source: BibSource) -> Vec<String>;  // names + title words
pub enum Severity { Error, Warning, Info, Hint }    // serde lowercase
pub struct LintDiagnostic {
    pub from: usize, pub to: usize,  // **UTF-16 code-unit offsets** into the text (CodeMirror positions)
    pub severity: Severity,
    pub kind: String,                // "syntax" | "style" | "spelling" | "grammar"
    pub rule: String,                // stable id, e.g. "unbalanced-brace", "spell", "harper:RepeatedWords"
    pub message: String,
    pub suggestions: Vec<String>,    // replacement texts for [from,to), best first (max ~6)
}
pub struct Linter { /* dictionaries/loaded state; Send + Sync */ }
impl Linter {
    pub fn new() -> Linter;
    pub fn lint(&self, text: &str, opts: &LintOptions) -> Vec<LintDiagnostic>;
    pub fn lint_with_words(&self, text: &str, opts: &LintOptions, project_words: &WordSet) -> Vec<LintDiagnostic>;
}
```

Spelling and grammar use Harper with academic writing in mind:

* **Vocabulary:** `crates/lint/data/*.txt` (science and academic terms, scientists' names and the
  adjectives formed from them, abbreviations and units) is merged into Harper's curated dictionary,
  so Harper neither flags these words nor suggests splitting them (`waveguide` → `wave guide`).
* **Word formation** (`vocab.rs`): plurals, `-ly` adverbs, common prefixes (`non`, `multi`, `nano`, …),
  compounds of two nouns of at least four letters each (`wavevector`) and UK → US spelling variants of known words
  are accepted, with guards against common misspellings (`datas`, `basicly`, `untill`, `misspeled`).
* **Names:** a capitalized word before "et al." is a name; the app passes the names and title words of
  the project's bibliography (`.bib` files and `thebibliography` blocks, see `src-tauri/src/bibwords.rs`,
  cached per file) as `project_words`.
* **Grammar:** rules that misread technical prose are off (`InflectedVerbAfterTo`: "to excited
  states") or filtered (hyphenated compounds, `(a)` panel labels, mass-noun findings only for nouns
  that are uncountable in academic English too, such as `information`); pure style opinions (Oxford comma,
  `all of the`) are off and the comma after discourse markers is shown as information.
* A project's spell-check language overrides the app setting only when chosen for that project
  (`spellLanguageChosen`).

---

## Templates (`/templates/<id>/`)

```
templates/<id>/template.json
{
  "id": "ieee-conference",
  "name": "IEEE Conference Paper",
  "category": "Journal & Conference" | "Thesis" | "Report" | "Article" | "Presentation" | "CV & Letter" | "Poster" | "Homework & Notes" | "Book",
  "description": "one sentence",
  "engine": "pdflatex" | "xelatex" | "lualatex",
  "mainFile": "main.tex",
  "bibTool": "bibtex" | "biber" | null,
  "tags": ["ieee", "two-column"]
}
templates/<id>/main.tex (+ refs.bib, chapters/, figures/ as needed)
```
Every template must compile with TeX Live (full) without network access and without files that are not
in TeX Live or in the template itself.

## Frontend data (`/src/data`)

* `latexCompletions.ts` — command, environment and snippet completion data (see file header).
* `symbols.ts` — math symbol palette data.

---

## In-app updates

`tauri-plugin-updater` does the network and signature work; `src-tauri/src/updates.rs` decides how this
copy updates and exposes the commands `update_info`, `update_check`, `update_download` (progress:
`update-progress` events), `update_cancel` and `update_install`. The frontend state lives in
`src/updates.ts` (automatic check 8 s after start-up, then daily, when `updates.autoCheck` is on), the UI in
`src/components/Updates.tsx` (Settings → Updates and the bottom-corner notice). Before installing, the
webview saves every open file and refuses to continue if any could not be saved. The Windows portable copy
is updated by `install_portable`, which swaps files in its folder; everything else goes through the plugin.
Releases, the manifest format and the signing key are described in [RELEASING.md](RELEASING.md).

## Live collaboration (preview)

`src-tauri/src/collab/` (Tauri-free, tested in-process) + `src/collab.ts` and `src/components/LivePanel.tsx`.

* **One endpoint per shared project.** Each project gets its own iroh endpoint and Ed25519 key on each
  computer (secrets in the system keychain; `secrets.json` only under `VELLTEX_TEST_PROFILE`), so one
  person's projects cannot be linked by network identity.
* **Members (`roster.rs`):** a chain of member-list versions, each signed by its author and naming the
  BLAKE3 of the previous one; version 1 is signed by the host named in the invite. Every member checks
  that each version was allowed by the one before (`check_transition`): roles host / co-host / editor /
  read-only; co-host rights (`invite`, `remove`, `roles`) granted only by the host; removed members are
  banned for good; the content key epoch and invite hashes; the sync mode; what read-only members see;
  `ended` when the host stops sharing. Concurrent versions with one number: the host's wins
  (`wins_over`), a co-host's lost removal is redone. Read-only members never get the list: servers send
  them a `ViewerView` (with members only if the host allows it).
* **Sync modes:** mesh (default; every editor with every editor, works while the host is offline),
  through host and co-hosts, or through the host only. `Roster::serves` decides who accepts whom; anyone
  dials whoever it would be connected with (`dial_targets`), duplicates keep the connection the lower
  id opened. Every update is passed on to the other connected peers (only if it changed something).
* **Wire format:** `proto::PROTOCOL_VERSION` (3) is carried by the ALPN (`velltex/collab/3`), the
  `Hello`, the invite ticket and the frames' associated data, so builds that disagree refuse each
  other. The test `wire_format_is_frozen_per_version` fingerprints a sample of every message, the
  ticket and a signed member list: changing the format without raising the version fails it.
* **Transport:** QUIC + TLS 1.3 via iroh (`tls-aws-lc-rs`). The endpoint offers X25519MLKEM768 first
  and X25519 second, because iroh uses one provider for peers *and* relay servers and n0's relays have
  no post-quantum group; every member connection is checked after the handshake
  (`crypto::require_pq`, reads noq's `negotiated_key_exchange_group`) and closed (code 6) otherwise.
  Relay per project: n0 public, own `iroh-relay` URL, or off (direct only). Each project's endpoint
  binds the UDP port it got the first time again on every start (`SessionConfig.port`, a new one only
  if it is taken), so the addresses members saved stay right after restarts and a port can be forwarded.
  Stopping a session saves, tells the peers, and returns: the endpoint finishes closing in the
  background (`CLOSING`), because closing waits for peers to acknowledge, which one that went away
  never does (about 3 s). Starting the same project again waits for that close first, and then tries
  its port for up to 2 s (on Linux the socket is let go a moment after the close, when the endpoint's
  last tasks end), so it gets its port back; quitting the app gives the closes 1.5 s.
* **Keys (`crypto.rs`):** frames are sealed with XChaCha20-Poly1305 under an epoch-numbered key: epoch 0
  is the handshake key from the invite (Hello, member lists, key handover only); epochs ≥ 1 are content
  keys. Removing a member makes a new content key, its hash goes into the member list, and it is handed
  to members in good standing sealed with a TLS-exporter key of each connection (`session_key`). A
  removed member cannot read anything sent afterwards and is refused by everyone who has the new list
  (an editor is shown the signed version that removed it).
* **Removal:** the removed member's app records it in `<local data>/collab/removed.json`
  (`RemovalRecord`, kept even when the session is deleted): it never dials the project again, and
  answers anyone who still dials it with a refusal plus the signed member-list versions the dialer
  lacks, so a member whose list is out of date drops it too. It joins the project again only through
  an invite link made after the removal (by the host, or a co-host who may invite: the same right
  as inviting anyone), and then as a new member: a new identity (the old one stays banned), a new
  folder, the old copy left as a plain local copy. Links from before are dead (removal renews them)
  and also refused by the app itself, from the invite hashes it saw (`RemovalRecord::old_invites`),
  in case it reaches a co-host whose list is out of date; a removed read-only member, who never sees
  the list, relies on the renewal alone. Only signed
  versions change a list; a peer's say-so never does. The host (only) can add a `WipeOrder` (signed by
  the host, kept in the member list for good) when removing someone: that member's app closes the
  project without saving and deletes the copy for good, together with its session and keys, but only
  the folder VellTeX made when joining (`SessionConfig.joined_into`), never a folder elsewhere. A
  read-only member, who never gets the member list, is handed the order with the refusal. Copies still
  in use are deleted at the next start (`finish_pending_wipes`).
* **Content:** a Yjs-compatible document (`yrs`): map `files` (path → `Y.Text`, or
  `blake3:<hex>:<size>` for binary files fetched on request and hash-checked) and map `meta`.
  Rust owns the document and the disk; the window keeps a mirror `Y.Doc` bound to CodeMirror with
  `y-codemirror.next` and never saves shared files. Read-only members' updates are never applied; their
  folder mirrors the document (local changes are put back) and their editor is read-only.
* **Names differing only in letter case or accents** (`Fig.tex`/`fig.tex`; `é` as one character or two)
  are one file on Windows and macOS, two on Linux (`files::fold`). Only one of them is shared: a second
  file under another spelling of a shared name is not taken in, and the window says so once
  (`collab-not-shared`). Changing only the case or accents of a file is a rename, also for collaborators
  (`ingest_in`; `on_disk` tells a rename here from a collaborator's not yet written here). A
  collaborator's rename keeps the file and renames it when it is written: Windows and macOS find it
  under the new name; on Linux `Core::renames` remembers the old one (and `import_folder` finds it
  again after a restart from the manifest). If two members
  add such names at the same time, every computer writes the first in byte order and never the others
  (`Core::shown`), so neither overwrites the other; both stay in the document.
* **Saves by other programs:** taken in as a 3-way merge against the text the session last wrote to or
  read from that file (`Core::base`): only the disk's own changes are applied to the document, so a save
  that races a collaborator's edit keeps both. Before writing a file, `flush_writes` takes in a save the
  folder watcher has not reported yet instead of overwriting it. The folder watcher ignores files
  being opened or read (Linux reports those too) and takes changes in 300 ms after the first one,
  however many events follow, so a program that keeps reading the files cannot hold them back.
* **Offline deletions:** `manifest.json` lists shared files that were on disk; on resume, a file the
  document has, the manifest lists and the disk lacks was deleted while the project was closed and is
  *held* (not written, not deleted for everyone) until the user restores it or deletes it for everyone.
* **Cursors:** y-protocols awareness from the window, relayed by Rust once per (origin, counter);
  hidden from read-only members who may not see the member list. Presence also marks members online.
* **Activity:** every member signs its own entries (time, actor, action, file or member); entries are
  merged by (actor, seq) via `ActivityHave` summaries; edits to one file within two minutes form one
  entry. Read-only members get it only if allowed.
* **Local history:** files written by the session (collaborators' and the editor's edits) go into local
  history like saved files: the original as a protected version, then at most one version per 5 s.
* **Safety:** every path from a peer passes `files::is_shared_path` + `resolve_in` (no `..`, drive
  letters, device names, `.velltex`/`.git`, build files); deletions go to the trash; compiles of shared
  projects always run without shell-escape.
* **State:** `<local data>/collab/<share>-<folder key>/` holds `session.json`, `doc.bin`,
  `rosters.json` or `view.json`, `activity.json`, `manifest.json` and `addrbook.json`.
* **Tests:** `collab::tests` runs whole sessions (several members, real connections and folders) on every
  CI system; `load_many_files_and_members` (`--ignored`, sized by `VT_LOAD_*`) is the load test;
  `through_the_public_relay` (`--ignored`) needs the internet. CI's "two windows" job runs
  `agent/test/collab-two-apps.mjs` on Linux and macOS: `two_apps_setup` makes a host and a member, then
  two VellTeX windows type through their editors.
* **Member list checked on start (`ListCheck`):** someone else may have removed a member or changed a
  role while this computer was away (when the host or a co-host who may remove members or change roles
  is not this member). Until a host or co-host has shown its list (and this computer has caught up
  with it), content (the document, activity, cursors and files) goes only to and from the host and
  co-hosts, and nobody new is admitted (joiners knock again every 3 s). With none of them reachable
  within `LIST_WAIT` (10 s), it syncs with everyone the list names, as before. This guards against
  a modified app too: what is refused is decided by the members' own apps, not by the removed one.
* **Known limits:** a removed member that has not yet learned of its removal (it was offline then, and
  since has met only members whose list is just as old, with no host or co-host reachable within
  `LIST_WAIT`, or a host or co-host whose list is just as old) can still sync with them until one of
  them reaches anyone with the newer list; once it knows, its app refuses and spreads the proof, which a
  modified app would not do. A co-host whose list is out of date and that finds no other host or
  co-host within `LIST_WAIT` still admits links renewed while it was away. The removal record and the
  deletion are enforced by VellTeX itself: a copy made outside VellTeX, or a modified app, keeps what
  it already had (nothing sent after the removal is readable to it). With the relay off, a member whose
  IP address changed (another network) is found again only through another member.

## Implementation notes (learned while testing)

* **SyncTeX and `\chapter`.** With `\input`-ed chapters, the page that `\chapter` flushes with `\clearpage` is
  recorded with the `\chapter` line as its tag (TeX Live's own `synctex` tool behaves the same). VellTeX
  corrects for this in both directions:
  * `forward()` skips a page whose top-level box is tagged with the requested line when a later page also
    matches, so `\chapter{…}` jumps to the chapter heading.
  * `inverse()` uses the smallest line-sized box containing the click. If there is none (a click between
    lines), it descends from the page box into the nearest child box of vertical lists. It resolves the line
    from the file most of the line's records come from (box tags can be stale) and never answers with
    generated files (`.toc/.lof/.aux…`).
* **Precompiled preamble.** Formats are named `vtpre-<signature>.fmt` in the build dir. The signature covers
  the TeX version, the preamble text, local `.sty/.cls/.def/.cfg` files and files `\input` from the
  preamble. A compile with the format that errors inside the preamble, or mentions mylatexformat, is
  retried without it, and that signature is marked incompatible.
* **Editor documents.** Each open file keeps its own `EditorState`, so undo history survives tab switches.
  A freshly created `EditorView` is never bound to a document until that document's state is loaded. This
  prevents an empty view state from being saved over a file when the editor remounts.
* **History baseline.** The first time VellTeX overwrites a file, its original content is stored as a
  labelled version ("Before first edit in VellTeX"). Later edits within 2 minutes are grouped into one version.
* **History restore.** Grouping rewrites the latest unlabelled version, so a restore within 2 minutes of an edit
  would overwrite the text it replaces. Restore therefore saves the open document, pins the current text with
  `history_checkpoint` (labelled "Before restoring …"), and only then writes the old version.
* **Saving and closing.** `flushDoc` captures the document when it is called, so closing a tab right after
  typing still saves. Rename, move and delete save the affected documents *before* touching the disk, so
  no later save can recreate a file at its old path.
* **Project index.** `rebuildIndex` reads every text file of the project, so it runs only when the
  file list changes (`treeKey`), not on every tree refresh; files changed on disk (by a collaborator,
  Git or cloud sync) are re-read one by one (`reindexFromDisk`). In a 400-file shared project the
  whole rebuild per write once made every window fall tens of seconds behind its collaborators.
  Folder events compare the project path with `samePath`: the watcher keeps the spelling it started with.
* **Programmatic edits to another file.** The editor view is shared by all tabs and loads a document
  asynchronously after `openFile`. Code that opens a file and then edits it (Apply AI fix) must wait with
  `viewForFile(file)`; checking the store's `activeFile` is not enough.
* **Local and sandboxed compiles.** See [SANDBOX.md](SANDBOX.md). In short: `build::run_tool` is the only place
  that starts TeX tools, always through a `sandbox::Runner`. Paths given to a tool come from `Runner::path`, list
  separators from `Runner::list_sep`, and text a tool wrote goes through `Runner::to_host`.
* **Path containment and MSIX redirection.** `util::is_within_dir` checks paths lexically and then only
  rejects symlinks/junctions below the base that point outside it. It deliberately does not compare
  `canonicalize()` results: on Windows, when VellTeX is started from a packaged (MSIX) app (e.g. a terminal
  embedded in another packaged application), Windows redirects writes under `AppData` to
  `AppData\Local\Packages\<app>\LocalCache\…`, so build outputs canonicalize outside the logical builds folder
  and every PDF would be rejected. The same redirection means such a process sees its own copy of the
  settings file.
* **Word (.docx) conversion** (`src-tauri/src/docx.rs` + crate `vt-docx`). Two converters behind one setting
  (`docx.converter`: `auto` | `pandoc` | `builtin`). Pandoc is found via the `docx.pandocPath` setting, the
  copy installed by the built-in setup, a portable `tools/pandoc/` next to the executable, `PATH`, or the
  standard install folders of each OS; in `auto` mode a Pandoc failure falls back to the built-in converter
  with a warning.
  * Import writes `main.tex` + images; afterwards `fix_unicode_for_latex` maps common Word symbols to
    `\ensuremath{…}` commands and normalizes Unicode spaces, and the project switches to XeLaTeX when
    characters pdfLaTeX cannot handle remain (CJK text also sets Pandoc's `CJKmainfont`).
  * Export prepares the LaTeX for either converter: `\input`/`\include`/`\subfile`/`\import` are expanded
    (comments dropped outside verbatim), `\ref`/`\eqref`/`\autoref`/`\cref`/`\pageref`/`\nameref` are replaced
    with the numbers from the last compile's `.aux` files, every `\includegraphics` is resolved to an absolute
    file (project, `\graphicspath`, then `kpsewhich`) and PDF/EPS figures are rasterized to PNG with TeX
    Live's Ghostscript (`rungs` on Windows, `gs` elsewhere). Pandoc gets `--citeproc` with the `.bib` files and an embedded numeric CSL
    style (`docx_numeric.csl`) when the document cites numerically.
* **Gemini provider** (`ai.rs`). `POST https://generativelanguage.googleapis.com/v1beta/models/{model}:streamGenerateContent?alt=sse`
  with the key in `x-goog-api-key` (never in the URL, never to a configurable host). The model id is
  validated before it goes into the URL path. The effort setting maps to `thinkingLevel` (`XHIGH` only on
  Gemini 4 Neon/Hydrogen, clamped to `HIGH` on Carbon/Argon); parts marked `thought: true` are not shown.
* **UI-test hook for file dialogs.** `src/fileDialogs.ts` lets automated tests answer open/save dialogs through
  `window.__vtDialogStub`, in development builds only (`import.meta.env.DEV`).
