**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.4

* VellTeX keeps your draft open if saving fails. Switching projects saves edits made during the switch, and a failed switch restores file watching for the current project.
* ZIP exports, templates, and cloud copies include pending edits. Stopping a compile prevents a late PDF from replacing the preview.
* Project-wide search and replacement now agree on whole words and line boundaries. Matches far along a Unicode line are visible in the preview.
* AI suggestions remember which file and selection they belong to. Streaming replies handle multiline events, and the Stop button also works while a request is starting. Settings report credential-store errors when removing API keys.
* Citation completion uses fields from the correct bibliography entry. Macro completion counts all parameters of a definition and ignores commented-out definitions.
* The compiler CLI returns a failure exit code for invalid LaTeX and keeps its JSON output readable by other tools.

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
