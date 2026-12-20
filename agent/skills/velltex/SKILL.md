---
name: velltex
description: Write, fix and compile LaTeX documents in the VellTeX editor through its MCP tools (get_state, edit_file, compile, get_diagnostics, pdf_page_image…). Use when the user works on a LaTeX paper, thesis, slides or report in VellTeX, asks to fix compile errors, change the layout, add citations or figures, or refers to "this paragraph/section" in the document they have open.
---

# Working in VellTeX

VellTeX is a local LaTeX editor. Its tools act in the window the user is looking at.

## Workflow

1. **`get_state` first.** It gives the open project, the active file, the cursor line and the user's selected
   text. "This", "here", "the selection" mean what it reports. If no project is open, use `list_projects` and
   `open_project` (or `create_project` with a template from `list_templates`).
2. **Read before editing.** `read_file` (with `startLine`/`endLine` for long files; `lineNumbers: true` when you
   will cite lines). It returns the editor's content, including unsaved edits. A read returns at most 2000 lines;
   if the result says `truncated`, continue from `nextStartLine`.
3. **Edit with `edit_file`.** Exact-text replacement; each `oldText` must be unique, so include a few words of
   context. Several edits in one call become one undo step. Use `write_file` only for new files or full rewrites.
   Paths are project-relative (`chapters/intro.tex`).
4. **Compile and read the result.** `compile` returns status, errors and warnings with `file:line` and a
   suggested fix. Fix errors in order, starting from the first: later errors are often consequences.
   `get_diagnostics` gives TeX's context lines and full explanations; `get_log` with `grep` searches the raw log.
5. **Look at the output** when layout matters (figures, tables, equations, page breaks): `sync_to_pdf` finds
   the page of a source line, `pdf_page_image` renders it (use `region` from `sync_to_pdf` to zoom in),
   `pdf_text` checks text, numbering and `??` references cheaply.
6. **Before large changes** (restructuring, many files), call `history_checkpoint` with a clear label so the user
   can return to that point from History.

## Shared projects (live collaboration)

* `get_state` → `collab` is set when the project is shared: your `role`, `readOnly`, and `others` (which file each
  collaborator has open). Read-only? Read, search, compile and explain, but don't try to edit.
* Collaborators see every edit live. Keep edits small and avoid rewriting a file another member has open;
  `collab_status` shows members, roles and the activity record.
* Sharing, invite links, member changes, sync mode, deletions and leaving (`collab_*`) only when the user asks.
  Give invite links to the user; never send or post them yourself.

## Fixing common problems

* `File 'x.sty' not found` → `find_package` with `x.sty`, then `install_packages`, then `compile`.
* Undefined references or citations after edits → compile again (VellTeX reruns as needed); if they stay,
  check the label/key spelling with `search`. `compile` with `clean: true` fixes stale `.aux`/`.bbl` files.
* Unicode or font errors with pdfLaTeX → consider `project_settings` `engine: "xelatex"` (ask the user first).
* New citation → `search_papers`, then `add_citation` with the DOI or arXiv id; cite the returned key.
* Spelling/grammar pass → `check_file`; technical words the user confirms → `project_settings` `addWords`.

## Etiquette

* The user may be typing in the same window. Keep edits focused; don't rewrite files wholesale.
* Don't change app settings (`update_settings`) or project settings unless asked.
* Point the user at results with `open_file` / `select_text` (editor) or `sync_to_pdf` (PDF), and use `show` with
  a short `message` for a notification when a long task finishes. `show_folder` opens the project folder (or an
  export's folder inside it) in the file manager.
* To take back an edit, `undo` (or `undo` with `redo: true`) works like Ctrl+Z / Ctrl+Y in that file's editor.
* `git push`, `delete_file`, `install_packages`, `setup_tex` installs, `manage_project` trash, exports to paths the user did not
  name and `export` with `overwrite` need the user's OK.
* No TeX found (`get_state` → `tex: null`)? `setup_tex` reports what is missing and can start VellTeX's own install.
