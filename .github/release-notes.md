**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.2.4

* **Optional Docker sandbox for documents you don't trust.** With Docker installed, VellTeX can run TeX in a container that has no network access, can read only the project and can write only to its build folder. It is off by default. Turn it on in **Help → Accessories** for projects not created in VellTeX or for everything, or for one project in **Settings → This project**.
* **Not tested on macOS yet.** The sandbox has been tested with real containers on Windows and Linux only. Compiling without it is unchanged on all three systems.
* **If Docker isn't available,** a project that belongs in the sandbox is not compiled, instead of being compiled unprotected.
* **Accessories.** "Install TeX Live & Pandoc" is now called **Accessories**. It also detects Docker, shows how to install it and downloads TeX Live for it (about 3 GB).
* **Safer cloned and opened projects.** A project you clone or open for the first time can no longer arrive with shell escape already switched on.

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
