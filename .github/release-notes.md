**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.5

* **Build, caching, and file safety:** Bounded compiler log capture and cancel cleanup prevent hangs and runaway memory; preamble caching now tracks `\input`/`\include`/local `.sty`/`.cls` dependencies; generation counters prevent stale TeX distro, package cache, or clean-build races; Windows UNC paths, reserved device names, symlink imports, and case-insensitive `% !TeX program =` headers are handled safely.
* **Local history, Git, and Word/LaTeX conversion:** History coalescing now anchors to the first save in each window and cleans up superseded objects; Git status uses NUL-delimited parsing for paths with spaces and initial commits; built-in `.docx` conversion improves math spacing (`\kern`/`\mkern`), nested `\text{...}` math, `\href` options, macro URL expansion, KOMA `\addsec`, and backslash zip paths; Pandoc `--resource-path` now uses OS-native separators.
* **Editor, PDF viewer, and instant checks:** Fixed CodeMirror snippet escaping for selections with braces/LaTeX, accurate even/odd backslash `%` comment masking, Vim state preservation across settings updates, PDF viewer canvas LRU eviction and search/render race fixes, SyncTeX overflow/zero-size guards, and `vt-lint` diagnostic caching + countable scientific plural handling.
* **AI agent bridge and security hardening:** Recursive JSON Schema validation for nested objects/arrays/bounds, stricter path/settings/shellEscape/export protections, cross-project PDF cache isolation, per-file edit serialization, bounded HTTP request parsing, and atomic Unix token files.
* **Quality gates:** Added strict contract & security static linting (`scripts/lint-strict.mjs`), zero-warning Rust Clippy (`-D warnings`), and expanded frontend, agent webview, and Rust regression test suites.

### Downloads

| System | File |
|---|---|
| Windows 10/11 (x64) | `*_x64-setup.exe` (installer, no admin needed), `*_x64_en-US.msi`, or the portable `*-windows-x64-portable.zip` |
| macOS, Apple silicon (M1 and later) | `*_aarch64.dmg` |
| macOS, Intel | `*_x64.dmg` |
| Linux (x64) | `*_amd64.AppImage` (any distribution), `*_amd64.deb` (Debian/Ubuntu), `*.x86_64.rpm` (Fedora/openSUSE) |

On first start, VellTeX checks for TeX Live and Pandoc and offers a one-click installation if they are missing.

### Unsigned builds

These builds are not code-signed yet:

* **Windows:** if SmartScreen warns, choose *More info → Run anyway*.
* **macOS:** if macOS says the app "is damaged" or "cannot be opened", move it to Applications and run
  `xattr -dr com.apple.quarantine /Applications/VellTeX.app` in Terminal (or right-click the app → *Open*).
* **Linux AppImage:** make it executable first: `chmod +x VellTeX_*.AppImage`.
