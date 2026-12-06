**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.8

* **AI agents always use the newest VellTeX.** The MCP server that agents (Claude Code, Codex, Cursor, Gemini CLI, …) start now follows the newest installed release: it connects to a release in preference to a development build, starts the installed release when VellTeX is not running, and takes its tool list from the running app, so agents keep working across updates without changing their configuration.
* **Windows:** agents now run `%USERPROFILE%\.velltex\agent\bin\velltex-mcp.exe`, a copy of VellTeX that it refreshes after every update, so an update no longer disconnects running agents. **Settings → AI agents** shows the new command; if you added VellTeX to an agent before, replace the old path with this one once.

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
