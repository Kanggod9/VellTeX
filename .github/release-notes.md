**VellTeX** is a fast, local, Overleaf-compatible LaTeX editor.

### What's new in 0.1.1

**Spelling and grammar checking for academic writing**

* Built-in scientific vocabulary (physics, optics, quantum science, mathematics, computing, engineering,
  chemistry, biology), scientists' names and the adjectives formed from them (*Markovian*, *Hermitian*),
  and common abbreviations and units (*Eq.*, *Figs.*, *Ref.*, *nm*, *meV*).
* Regular forms of known words are accepted: plurals, *-ly* adverbs, prefixes (*nonradiative*,
  *multimode*) and compounds (*wavevector*), while common misspellings are still caught.
* Names are recognized: a name before "et al." is never flagged, and the names and title words of a
  project's bibliography (`.bib` files and `thebibliography`) are accepted automatically.
* New default language **English (US + UK spellings)**. A project follows the app setting unless a
  language is chosen for it in *File → Project settings*.
* Far fewer false grammar alarms in technical prose (hyphenated compounds, figure labels such as *(a)*,
  "transitions to excited states", countable technical nouns such as *excitations*); pure style opinions
  such as the Oxford comma are off.
* *Add to dictionary* and *Ignore rule* now update the underlines at once, and *Add to dictionary* is
  also offered for "write as two words" suggestions.

**Setup**

* Choose where TeX Live and Pandoc are installed (*Set up TeX & Pandoc → Change…*); the default
  location is unchanged. Folders that need administrator rights are refused, and a cloud-synced folder
  (OneDrive, Dropbox, Google Drive, iCloud) gets a warning.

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
