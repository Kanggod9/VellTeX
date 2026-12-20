**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.2.1

* **AI agents can work in shared projects.** VellTeX's agent interface (MCP, CLI, HTTP) now covers live collaboration, with eight new tools: see whether a project is shared, the members, their roles, who is online and which file each one has open, and the activity record (`collab_status`); start sharing (`collab_share`); make or renew invite links for you to send (`collab_invite`); join from an invite link (`collab_join`); change roles and co-host permissions or remove a member (`collab_member`); change the sync mode and what read-only members see (`collab_settings`); decide about files deleted while VellTeX was closed (`collab_deletions`); and stop sharing or leave (`collab_stop`).
* **Agent edits in shared projects reach your collaborators reliably.** An agent's edit to a shared file that is open in a background tab, or not open at all, now goes into the shared document like typing does. Undo takes back only this computer's edits, never a collaborator's, and read-only members get a clear refusal instead of a change that is thrown away. `get_state` tells the agent your role and which file each collaborator has open, so it can avoid rewriting a file someone is working in.
* Works with VellTeX 0.2.0 on the other computers: collaborators don't need to update at the same time.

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
