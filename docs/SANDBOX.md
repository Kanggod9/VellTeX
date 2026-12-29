# Local and sandboxed compiles

VellTeX can run the TeX tools in two places: directly on this computer (the default, and all there is without
Docker), or in Docker containers. Docker is an accessory like Pandoc. VellTeX detects it and explains how to
install it, but never needs it.

| File | Role |
|---|---|
| `src-tauri/src/trust.rs` | Decides **whether** a project is sandboxed. |
| `src-tauri/src/tex/sandbox.rs` | Knows **how**: finds Docker, checks the image, builds the `docker run` command, translates paths. |
| `src-tauri/src/tex/build.rs` | The compile orchestrator. The same code for both; it only talks to a `Runner`. |
| `src-tauri/src/setup.rs` | `docker_status` and `setup_pull_image` for Help → Accessories. |

```
commands::compile
   │  trust::decide(app setting, what is known about the project, shared?)
   ├─ local ────► AppState::distro()          TeX Live / MiKTeX found on this computer
   └─ sandbox ──► AppState::sandbox_distro()  Docker + image, or an error (never "local instead")
                      │
                  build::compile(distro)
                      │  run_tool(runner, tool, args)
                      ├─ local:   /usr/bin/pdflatex …
                      └─ sandbox: docker run … <image id> timeout … pdflatex …
```

## Which projects are sandboxed

The app setting `sandbox.mode`:

* `off` (default): none, except projects the user put in the sandbox.
* `untrusted`: all projects VellTeX did not create here itself from a built-in template. Shared projects
  count as untrusted, because others can change them.
* `always`: all, without exceptions.

A decision for one project (Settings → This project) wins over `off` and `untrusted`.

What is known about projects is in `trust.json` in VellTeX's settings folder, **never in the project**, where a
downloaded archive could bring its own. No entry means "unknown", hence untrusted. A folder moved outside
VellTeX is therefore sandboxed again; moves, renames and copies inside VellTeX carry the entry along; importing,
cloning, joining or deleting a project clears it. AI agents can read the state, but cannot change it.

**Fail closed.** If a project needs the sandbox and Docker is missing, stopped or without its image, nothing is
compiled. Falling back would drop the protection exactly when someone relies on it.

## The container

One new container per tool, removed when the tool ends (starting one takes about 0.2 s):

| Restriction | Options |
|---|---|
| No network | `--network none` |
| No privileges | `--cap-drop ALL`, `--security-opt no-new-privileges`, an unprivileged `--user`, Docker's default seccomp and AppArmor profiles |
| Nothing to change | `--read-only`; only `/tmp` (in memory) and the build folder can be written |
| Bounded resources | 4 GB of memory, 512 processes, 4 GB per file, and `timeout` in case VellTeX itself is killed |
| No surprises | `--pull never`, and the image is run by the immutable ID that was checked |

| On this computer | In the container | Access |
|---|---|---|
| project folder | `/velltex/project` | read only |
| `.git` and `.velltex` in it | empty folders | (hidden: credentials, history) |
| `builds/<project>` | `/velltex/build` | read and write |

**The build folder is a border.** The container writes to it and VellTeX, which is not sandboxed, then reads and
writes there too. A link planted as, say, `main.vt-bibsig` would send VellTeX's next write to a file of the
attacker's choice. So after every tool `remove_special_files` deletes everything but plain files and folders,
while no container is running. `Runner::prepare_build_dir` also empties the folder when a project changes between
local and sandboxed compiles (or images), so local TeX never loads formats or auxiliary files made in a sandbox. The
note about who made them is `builds/<project>.runner`, next to the folder, out of the container's reach.

## Paths

The container's paths are the same for every OS and project. `Runner` translates:

* **in:** `Runner::path` for arguments and environment variables, `Runner::list_sep` for lists such as
  `TEXINPUTS` (always `:` in the container, even on Windows);
* **out:** `Runner::to_host` for logs, tool output and the recorder file. SyncTeX data is rewritten on disk once
  per compile (`localize_synctex`), so everything reading it later needs no special case.

Mount sources are canonicalized first. That resolves links, junctions and `subst` drives, and the private
`AppData` of packaged (MSIX) apps, none of which the engine can see.

## Differences between systems

| | File owner (`--user`) | Good to know |
|---|---|---|
| **Windows** (Docker Desktop) | any; `1000:1000` | Drive paths work with spaces, commas and Unicode. `\\server\share` cannot be mounted and is refused with an explanation. Docker must use Linux containers. |
| **macOS** (Docker Desktop, OrbStack, Colima) | the user's own IDs | **Not tested yet.** Docker Desktop shares `/Users`, `/Volumes`, `/private`, `/tmp` by default; a project elsewhere must be added under File sharing. Apps started from the Dock have a short `PATH`, so `docker` is also looked up in the usual folders. |
| **Linux** (Docker Engine) | the user's own IDs | Otherwise output would belong to root. With `userns-remap`, `--userns host` keeps the IDs meaningful. |
| **Linux** (rootless, or Docker Desktop) | `0:0` | Root in there *is* the user outside; any other ID could not write. |
| **Linux with SELinux** (Fedora) | as above | `label=disable`, because `:Z` would relabel the user's files on disk. The other layers stay. |
| **Linux, Snap package of Docker** | as above | Cannot read hidden folders in the home folder, where the build folder is. Use Docker's own packages. |

File names are case-sensitive in the container on Linux and may be so elsewhere: `Figure.PNG` included as
`figure.png` can fail, as it does on Overleaf.

**Docker Desktop asks before it shares a folder**, in a window of its own, and `docker run` waits for the answer.
If no container exists after 4 seconds, the compile button therefore shows "Docker asks to share the folder"
(progress stage `docker-permission`). An unanswered question ends as an explanation, not as a TeX timeout.
VellTeX never answers it for the user. If the answer comes after the compile gave up, Docker still creates the
container but nothing starts it; `detect` removes such containers after an hour. Folders added under Settings → Resources → File sharing are not asked about, nor are
their subfolders: adding the projects folder and VellTeX's `builds` folder there avoids a question per project.

A Docker context pointing to another computer (TCP, SSH) is refused: it would mount that computer's folders.
On Linux, membership of the `docker` group amounts to administrator rights, which is why the instructions
recommend rootless mode.

## Limits

* **Untested on macOS.** The app and its other tests run there, but no document has been compiled in the sandbox on
  a Mac yet. Folder sharing and file ownership are what to check first (`npm run test:sandbox`). When it passes,
  remove this note, the ones in the table above and in `README.md`, and the line on the Docker card in
  `SetupDialog.tsx`.
* Only compiling is sandboxed. Pandoc and Ghostscript (Word import and export) run locally.
* Packages cannot be installed into the image on demand, so VellTeX does not offer to. The full image has
  everything in TeX Live. The small one lacks even `mylatexformat`, so there the preamble is never cached.
* The project folder is read-only, so shell-escape tools that write next to the source (instead of to the output
  folder) fail.
* Containers share a kernel: the Docker VM's on Windows and macOS, the computer's own on Linux. A kernel
  vulnerability could be used to break out.

## Testing

`cargo test sandbox` and `cargo test trust` need no Docker. With Docker and an image:

```
docker pull texlive/texlive:latest-small
VELLTEX_TEST_IMAGE=texlive/texlive:latest-small npm run test:sandbox
```

On Windows and macOS, set `VELLTEX_TEST_DIR` to a folder Docker Desktop may share; otherwise it asks for the
temporary folder of each run.

`velltex-cli compile <project> --sandbox [--image <name>]` compiles one project in the sandbox.
