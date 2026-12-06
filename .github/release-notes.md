**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.6

* **In-app updates:** VellTeX now updates itself. It looks for a new release when it starts and once a day, and **Settings → Updates** shows what's new, downloads the update and installs it with one restart (your open files are saved first). This works for the Windows installer, the `.msi` and the portable zip, the macOS app, and the Linux AppImage, `.deb` and `.rpm`. The automatic check can be turned off in the same place.
* **Signed updates:** every update file is signed with the VellTeX release key and bound to its version. VellTeX discards a download whose signature does not match, so a tampered or swapped file is never installed.
* **Coming from 0.1.5 or older:** install this version by hand once (the file for your system below). From then on, new versions arrive in the app.

### Downloads

| System | File |
|---|---|
| Windows 10/11 (x64) | `*_x64-setup.exe` (installer, no admin needed), `*_x64_en-US.msi`, or the portable `*-windows-x64-portable.zip` |
| macOS, Apple silicon (M1 and later) | `*_aarch64.dmg` |
| macOS, Intel | `*_x64.dmg` |
| Linux (x64) | `*_amd64.AppImage` (any distribution), `*_amd64.deb` (Debian/Ubuntu), `*.x86_64.rpm` (Fedora/openSUSE) |

On first start, VellTeX checks for TeX Live and Pandoc and offers a one-click installation if they are missing.

The `.sig` files and `latest.json` are used by the in-app updater; you don't need to download them.

### Unsigned builds

These builds are not code-signed with a Microsoft or Apple certificate yet (the in-app updates are signed with VellTeX's own key), so the first install may show a warning:

* **Windows:** if SmartScreen warns, choose *More info → Run anyway*.
* **macOS:** if macOS says the app "is damaged" or "cannot be opened", move it to Applications and run
  `xattr -dr com.apple.quarantine /Applications/VellTeX.app` in Terminal (or right-click the app → *Open*).
* **Linux AppImage:** make it executable first: `chmod +x VellTeX_*.AppImage`.
