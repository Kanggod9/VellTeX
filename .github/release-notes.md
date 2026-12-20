**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.2.2

* **Hardened live collaboration security & protocol reliability:** blocks `.git`/`.velltex` regular-file injection, prevents co-hosts from banning the host/other co-hosts or demoting members with unsigned `ViewerView` messages, blocks roster rollback and multi-step fork ping-pong loops, fixes concurrent key-rotation desyncs, enforces strict per-frame incremental limits and timeouts against OOM/zombie connections, and blocks read-only viewer member-list probing, activity forgery, awareness spoofing, and address-book poisoning.
* **No lost edits in shared projects:** newly created or renamed shared files immediately bind to `Y.Doc` without discarding early typing, background shared tabs preserve collaborators' edits across saves and when stopping/leaving collaboration, Edit → Undo/Redo and Vim `u`/`Ctrl-r` no longer revert collaborators' edits, and background `.bib` citations, History restores, and Search Replace All sync cleanly through the shared document.
* **Project lifecycle, read-only enforcement & offline-deletion reliability:** trashing a shared project stops and forgets its session cleanly, renaming or moving a shared project migrates its collaboration state and keychain secrets, read-only viewer access is enforced across both the UI and backend commands (including Git, file operations, and AI fixes), offline-deleted files awaiting a decision stay persisted across restarts, failed atomic writes retry automatically, symlinked/macOS project folders watch reliably, and closing/wiping a project clears open dialogs without crashing.
* **Polished MCP collaboration tools:** `collab_invite` with `renew: true` and `role` now returns the new invite link, `insert_text` flushes shared edits before returning, `git` blocks read-only mutations, and `collab_member`/`collab_settings` reject empty permission patches. Works with VellTeX 0.2.0 and 0.2.1 on other computers.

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
