**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.2.0

* **Live collaboration (preview).** Share a project with an invite link and edit it together in real time: every keystroke reaches the others in a fraction of a second, and each computer keeps its own copy of the folder and compiles its own PDF. Computers connect to each other directly, end-to-end encrypted with a post-quantum key exchange; there is no account and no VellTeX server. Open a project and click **Share**, or choose **Join a shared project…** on the start screen. See the [guide](https://github.com/Kanggod9/VellTeX#live-collaboration-preview).
  * **Roles:** host, co-hosts (the host decides who may invite, remove or manage read-only members), editors and read-only members, with a member list showing who is online and which file each one has open, and an activity record.
  * **Three sync modes:** everyone with everyone (work goes on while the host is offline), through the host and co-hosts, or through the host only. Connect through n0's public relay, your own relay, or directly only (same network, VPN or port forwarding).
  * **Removing a member** changes the project's key, so nothing sent afterwards is readable to them, and their VellTeX refuses the project from then on; the host can also have their copy deleted. They can come back only through a new invite link, as a new member.
  * **Offline work merges** when you reopen the project. Files deleted while VellTeX was closed wait for your decision: restore them, or delete them for everyone. Files saved by other programs are shared too.
  * Everyone needs VellTeX 0.2.0: older versions can't join.
* **Share dialog:** with two cloud folders from one provider (for example a work and a personal OneDrive), choose which one to copy the project to.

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
