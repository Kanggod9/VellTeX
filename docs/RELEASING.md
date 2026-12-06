# Releasing VellTeX and in-app updates

## Making a release

1. Bump the version everywhere it appears (`npm run lint` checks they agree): `package.json` and the root
   entries of `package-lock.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, the crates in
   `src-tauri/crates/*/Cargo.toml` and `agent/bridge/Cargo.toml`, then refresh `src-tauri/Cargo.lock`
   (`cargo check` in `src-tauri/`).
2. Rewrite the **What's new in X.Y.Z** section of `.github/release-notes.md`. It becomes the body of the
   GitHub release, and the in-app updater shows that section as the update's notes.
3. Commit, push, then push a tag `vX.Y.Z`.

`.github/workflows/release.yml` then:

* creates a **draft** release;
* builds and signs the installers for Windows, macOS (Apple silicon and Intel) and Linux, and the Windows
  portable zip, and attaches them with their `.sig` signature files;
* checks that every installer and signature is attached, checks every signature against the public key in
  `src-tauri/tauri.conf.json`, and writes `latest.json` (the update manifest,
  `scripts/updater-manifest.mjs`);
* publishes the release and marks it **Latest**. Running copies of VellTeX find it from then on.

If a build job only failed for a passing reason (e.g. no macOS runner was free), re-run the failed jobs
(`gh run rerun <run id> --failed`); the draft release is reused.

## How in-app updates work

VellTeX checks `https://github.com/Kanggod9/VellTeX/releases/latest/download/latest.json` at start-up and
once a day (Settings → Updates; it can be turned off), and whenever someone clicks **Check for updates**.
Only a draft that has been published as *Latest* is ever offered.

`latest.json` names a download for each kind of install, keyed `{os}-{arch}-{installer}`:

| Key | File | How it installs |
|---|---|---|
| `windows-x86_64-nsis` | `*_x64-setup.exe` | the installer runs in passive mode, then reopens VellTeX |
| `windows-x86_64-msi` | `*_x64_en-US.msi` | `msiexec` in passive mode (may ask for administrator rights) |
| `windows-x86_64-portable` | `*-windows-x64-portable.zip` | VellTeX swaps its own files in its folder and restarts |
| `darwin-aarch64-app`, `darwin-x86_64-app` | `VellTeX_<arch>.app.tar.gz` | the `.app` is replaced, VellTeX restarts |
| `linux-x86_64-appimage` | `*_amd64.AppImage` | the AppImage is replaced, VellTeX restarts |
| `linux-x86_64-deb`, `linux-x86_64-rpm` | `*_amd64.deb`, `*.x86_64.rpm` | installed with `pkexec`/`sudo`, VellTeX restarts |

The `{os}-{arch}` keys point at the NSIS installer, the `.app` and the AppImage.

The running copy knows its kind because the Tauri bundler stamps it into each installer's executable;
`src-tauri/src/updates.rs` confirms it from where the program lives (for example an NSIS install has
`uninstall.exe` beside it) and recognises the portable copy by `VellTeX-portable.txt` next to
`VellTeX.exe`. A copy that was not installed from a release (a development build) can check for updates
but only links to the download page.

Every download is checked before anything is run or replaced: its minisign signature must come from the
update key and must name the version `latest.json` announces (`requireSignedVersion`), so neither a
tampered file nor a tampered manifest can install something else.

Versions released before in-app updates existed (0.1.5 and older) cannot update themselves: install
the first version that has them by hand once.

## The update signing key

The update key is a minisign key pair made with the Tauri CLI. Its **public** half is
`plugins.updater.pubkey` in `src-tauri/tauri.conf.json` (built into every copy of VellTeX); its **private**
half signs the release files in CI and lives only in the repository secrets:

* `TAURI_SIGNING_PRIVATE_KEY`: the contents of the private key file;
* `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: its password (not needed for a key without one; signing in CI
  then runs without asking).

To create one:

```sh
npx tauri signer generate -w ~/.tauri/velltex-updater.key   # asks for a password
gh secret set TAURI_SIGNING_PRIVATE_KEY < ~/.tauri/velltex-updater.key
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD           # paste the password
```

then put the contents of `~/.tauri/velltex-updater.key.pub` into `plugins.updater.pubkey`.

Keep a backup of the private key file and its password somewhere safe (e.g. a password manager). **If the
private key is lost, the copies already installed can never accept another update**; everyone would have
to install the next version by hand, and that version must carry a new public key. Never commit the
private key. If it leaks, make a new key pair, release a version with the new public key as soon as
possible, and tell users to update by hand.

The release fails early if the secret is missing, and the publish step fails if a signature does not
match the public key in `tauri.conf.json`, so a key mix-up never reaches users.

## Building locally

`npm run tauri build` signs the update files and therefore needs the private key. Without it, build with
`npm run tauri build -- --no-sign`, which makes the same installers without `.sig` files.

## Testing an update locally

Debug builds accept two overrides (ignored by release builds): `VELLTEX_UPDATE_ENDPOINT` (the URL of a
`latest.json`) and `VELLTEX_UPDATE_PUBKEY` (the public key to check signatures with). With a throwaway key
from `npx tauri signer generate`, sign a test file with
`npx tauri signer sign -f test.key --app-version 9.9.9 <file>`, write a `latest.json` that points at it,
serve both from `127.0.0.1`, and start a debug build (`npx tauri build --debug --no-bundle`) with the two
variables set. For the portable flow, copy the debug executable into an empty folder next to a
`VellTeX-portable.txt` first; the update then replaces the files in that folder.
