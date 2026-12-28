**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.2.3

* **Editing large projects.** VellTeX reuses unchanged text and file tree rows as you type. It reads closed files in batches when indexing labels and citations, and keeps newer edits when an older read finishes late.
* **More reliable pdfLaTeX builds.** A cached preamble could add a blank first page before a figure or table. This update fixes that layout issue and checks the saved format, compiler and project inputs before reuse. VellTeX rebuilds older preamble caches once.
* **Failed builds.** VellTeX now reports compiler and DVI conversion failures even when the log has no error message. It keeps a complete preview available for inspection and rejects PDFs with a missing header or end marker.
* **PDF search and SyncTeX.** Search reuses highlights, and repeated jumps between source and PDF use an index. Navigation also handles included files and more Windows filenames correctly.
* **Live collaboration.** File requests now queue when a peer is busy and resume when a connection is available. Edits in shared background tabs stay in sync.
* **History and agent tools.** VellTeX finds recent snapshots faster and does less work when an agent reads part of a long file or applies several edits together.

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
