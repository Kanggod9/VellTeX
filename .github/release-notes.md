**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.3

**AI agents**

* Agents now read long files in parts: one read returns at most 2,000 lines or 100,000 characters and tells
  the agent where to continue. Very large files, such as long bibliographies or generated tables, no longer
  flood the agent's context, so it keeps track of your task. Short files are read exactly as before.
* Very long single lines (generated or minified content) are shortened when read; a LaTeX paragraph written
  on one line is kept whole, so the agent can still edit it.

AI agents can control VellTeX since 0.1.2: set it up in **Settings → AI agents**, and see
[agent/README.md](https://github.com/Kanggod9/VellTeX/blob/main/agent/README.md).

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
