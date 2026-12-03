**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.2

**Let AI agents work in VellTeX**

* Agents such as **Claude Code, OpenAI Codex, Cursor, Gemini CLI, VS Code Copilot** and other
  [MCP](https://modelcontextprotocol.io) clients can now control VellTeX: open or create projects, read and
  edit files, compile, read errors with their explanations, look at PDF pages, jump between source and PDF,
  check spelling and grammar, add citations, use History and Git, and export.
* The agent works in your window: its edits to open files can be undone with Ctrl+Z and are kept in History,
  compiles update the PDF, and it can see the file, line and text you have selected ("fix this paragraph").
  A small indicator shows what the agent is doing.
* Set it up in **Settings → AI agents**, which shows a ready-to-copy configuration for each agent. Every
  agent uses the same server, the VellTeX program itself: `velltex mcp`. If VellTeX is not running, the
  agent's first action starts it.
* Agents without MCP can use the command line (`velltex agent call compile`) or a local HTTP API; see
  [agent/README.md](https://github.com/Kanggod9/VellTeX/blob/main/agent/README.md).
* Only programs running as you on your computer can connect (local connection plus a secret token), and
  the switch in Settings turns it off completely.

**Fixes**

* Double-clicking the PDF now jumps to the right file also when the project folder is reached through a
  symbolic link (on macOS such files were reported as "outside the project").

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
