**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.9

* **Opening project folders works again.** *Show in File Explorer* (Finder, file manager) on the projects page, *Show project folder* in the editor menu and *Open* next to the build cache in Settings now open the folder. Before, the first showed "not allowed by ACL" and the other two did nothing.
* VellTeX's window can now only open folders, never run a file, and a check in the build makes sure every button the window uses has the permission it needs.
* **AI agents can do more of what the menus do:** undo and redo (`undo`), save the project as a template (`save_as_template`), rename it (`project_settings`), duplicate, trash or forget projects (`manage_project`), open the project folder for you (`show_folder`), and check or start the TeX Live / Pandoc setup (`setup_tex`).
* Agents' exports to a folder that does not exist yet now create the folder instead of failing, and they no longer replace an existing file unless told to (the agent should ask you first).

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
