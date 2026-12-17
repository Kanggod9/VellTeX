**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.12

* **Fixed in-app update install on macOS, Linux, and Windows:** fixed a Tauri state mismatch in `update_install` that caused clicking *Restart and update* in `0.1.10`/`0.1.11` to fail with a `.manage()` error, added a build-time linter rule to prevent unmanaged `State` regressions, and prevented background update checks from racing with manual downloads. *(If you are updating from 0.1.10 or 0.1.11, install 0.1.12 by hand once so future in-app updates work automatically.)*
* **More accurate PDF exact-word sync & copying:** skips non-text arguments (`\cite`, `\href`, `\textcolor`, `\multicolumn`, `\hspace*`, optional short titles), preserves `\verb`/`\url`/verbatim blocks and `%` line-joins, improves OT1 accents (`\i`, `\~`, raised caps, zero-width combining marks, `l'école`), prevents off-line false-positive jumps, fixes Ctrl+C copying for ligatures/accents/curly quotes/split spans, fixes triple-click selection and rapid double-click races, and prevents the PDF zoom from collapsing to 20% while the Logs tab is open.
* **Smoother editor & Vim mode:** PDF double-click no longer forces Vim Normal mode into Visual mode, Vim/default keymaps and CodeMirror phrases stay synced across all open tabs, word flashes clear cleanly on tab switch and replay on repeat clicks, and external CRLF reloads clamp cursor positions safely.
* **Polished 18-language interface & MCP:** prevents stale async locale overwrites when switching languages quickly, reacts live to OS language changes in System mode, updates open Find/Replace panels and inline lint quick-fixes immediately on language switch, localizes remaining `OK`/`All`/Word Count/Git/History/macOS shortcut labels, validates `language` in MCP `update_settings`, and applies `open_file` cursor jumps synchronously on already-open files.

### Downloads

| System | File |
|---|---|
| Windows 10/11 (x64) | `*_x64-setup.exe` (installer, no admin needed), `*_x64_en-US.msi`, or the portable `*-windows-x64-portable.zip` |
| macOS, Apple silicon (M1 and later) | `*_aarch64.dmg` |
| macOS, Intel | `*_x64.dmg` |
| Linux (x64) | `*_amd64.AppImage` (any distribution), `*_amd64.deb` (Debian/Ubuntu), `*.x86_64.rpm` (Fedora/openSUSE) |

On first start, VellTeX checks for TeX Live and Pandoc and offers a one-click installation if they are missing.

VellTeX 0.1.6 and later update themselves (**Settings → Updates**). Coming from 0.1.5 or older, install this version by hand once.

The `.sig` files and `latest.json` are used by the in-app updater; you don't need to download them.

### Unsigned builds

These builds are not code-signed with a Microsoft or Apple certificate yet (the in-app updates are signed with VellTeX's own key), so the first install may show a warning:

* **Windows:** if SmartScreen warns, choose *More info → Run anyway*.
* **macOS:** if macOS says the app "is damaged" or "cannot be opened", move it to Applications and run
  `xattr -dr com.apple.quarantine /Applications/VellTeX.app` in Terminal (or right-click the app → *Open*).
* **Linux AppImage:** make it executable first: `chmod +x VellTeX_*.AppImage`.
