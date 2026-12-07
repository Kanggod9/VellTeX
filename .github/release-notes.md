**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.10

* **More reliable in-app updates:** verifies portable zip signatures before swapping files, enforces HTTPS GitHub download URLs and a size limit, prevents concurrent update checks, recovers cleanly if saving files or elevation fails during install, keeps update notifications intact during background checks, and avoids updating read-only macOS disk-image or App Translocation copies.
* **Hardened MCP & AI agent integration:** fixes dev-build auto-launch hangs when `VELLTEX_APP` is set, upgrades active MCP connections automatically to newer installed releases, makes Windows MCP launcher refresh crash-safe, refuses ambiguous or fuzzy names on destructive `manage_project` actions, prevents silent no-ops on `forget` for projects inside the Projects folder, blocks sensitive setting bypasses (`recentProjects`, `updates`, `ai.baseUrl`, null overwrites), handles `null` optional tool arguments cleanly, and supports `show_folder` on `.` with symlink containment checks.
* **Safer folder opening & templates:** `open_folder` rejects UNC network paths, traversal segments, and application/package bundles, auto-creates the build cache folder on first open, and `save_as_template` avoids ID collisions with built-in templates.
* **Stricter build & release verification:** expanded strict linter checks across `src/` and `agent/webview/` for Tauri plugin ACL coverage, tightened minisign manifest verification, and added release-workflow concurrency and asset guards.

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
