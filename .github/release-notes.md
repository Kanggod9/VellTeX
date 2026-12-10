**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.11

* **Double-click a word in the PDF to find that exact word in the source.** VellTeX used to jump only to the paragraph; it now selects the word itself in the editor, including words with accents, ligatures or hyphenation.
* **Accurate word highlight in the PDF:** double-clicking a word now highlights the whole word, never part of it and never the space after it.
* **The interface in 18 languages:** English, 简体中文, 日本語, 한국어, Français, Deutsch, Español, Português, Русский, Italiano, Čeština, Svenska, Türkçe, Norsk, Dansk, Nederlands, Polski and Suomi. VellTeX follows your system language; change it in **Settings → General → Interface language**. The switch is instant, with no restart.
* **Tidier toolbars:** the PDF toolbar keeps the page number and zoom visible in a narrow pane and with long labels.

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
