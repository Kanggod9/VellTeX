// Typed wrappers around the Rust backend (Tauri commands).
import { invoke } from "@tauri-apps/api/core";

export interface TexDistro {
  kind: string;
  name: string;
  versionLine: string;
  binDir: string;
  root: string | null;
  bundled: boolean;
  tools: Record<string, string>;
  texmfLocal: string | null;
  systemPackaged?: boolean;
}

export interface CloudFolder { provider: string; path: string }

export interface EnvInfo {
  tex: TexDistro | null;
  projectsRoot: string;
  git: boolean;
  gh: boolean;
  cloud: CloudFolder[];
  appVersion: string;
  buildRoot: string;
  os: string;
}

export interface ProjectMeta {
  name: string;
  mainFile: string;
  engine: string;
  bibTool: string;
  /** Used only when `spellLanguageChosen`; otherwise the project follows the app setting. */
  spellLanguage: string;
  spellLanguageChosen: boolean;
  dictionary: string[];
  tags: string[];
  archived: boolean;
  shellEscape: boolean;
  created: number;
  lastOpened: number;
  template: string | null;
}

export interface ProjectInfo {
  path: string;
  meta: ProjectMeta;
  modified: number;
  isGit: boolean;
  cloud: string | null;
  exists: boolean;
}

export interface FileNode { path: string; name: string; isDir: boolean; size: number; children: FileNode[] }

export interface TemplateInfo {
  id: string; name: string; category: string; description: string; engine: string;
  mainFile: string; bibTool: string | null; tags: string[]; path: string; user: boolean;
}

export interface Hint { title: string; explanation: string; suggestions: string[]; url: string | null }
export type LogLevel = "error" | "warning" | "typesetting" | "info";
export interface LogEntry {
  level: LogLevel; message: string; content: string; file: string | null; line: number | null;
  source: string; package: string | null; missingFile: string | null; hint: Hint | null;
}
export interface PassInfo { tool: string; label: string; ms: number; exitCode: number | null }
export interface CompileResult {
  status: "success" | "error" | "failure" | "cancelled" | "timeout";
  pdf: string | null; synctex: string | null; durationMs: number; passes: PassInfo[];
  entries: LogEntry[]; errors: number; warnings: number; typesetting: number;
  rawLog: string; bibLog: string | null; buildDir: string; outputFiles: string[];
  preambleCache: string; engine: string; mainFile: string; texCwd: string; consoleTail: string;
  pageCountHint: number | null;
  /** The tools ran in the Docker sandbox. */
  sandbox: boolean;
}
export interface CompileOptions {
  mainFile: string; engine: string; bibTool: string; haltOnError: boolean; draft: boolean;
  shellEscape: boolean; fastPreamble: boolean; includeOnly: string[] | null; maxPasses: number;
  timeoutSecs: number; clean: boolean;
}
export type SandboxChoice = "sandbox" | "local";
export interface ProjectSandbox {
  mode: "off" | "untrusted" | "always";
  choice: SandboxChoice | null;
  decision: { sandbox: boolean; reason: "always" | "chosen" | "off" | "shared" | "created" | "unknown" };
}
export interface PdfRect { page: number; x: number; y: number; w: number; h: number }
export interface InverseResult { file: string; line: number; column: number | null; inProject: boolean }

export interface LintOptions {
  structure: boolean; spelling: boolean; grammar: boolean; dialect: string;
  userWords: string[]; disabledRules: string[];
}
export interface LintDiagnostic {
  from: number; to: number; severity: "error" | "warning" | "info" | "hint";
  kind: string; rule: string; message: string; suggestions: string[];
}
export interface SectionCount { title: string; level: number; words: number }
export interface WordCount {
  words: number; headerWords: number; captionWords: number; headers: number; floats: number;
  mathInline: number; mathDisplay: number; characters: number; sections: SectionCount[]; files: string[];
}
export interface SearchHit { file: string; line: number; from: number; to: number; previewFrom: number; text: string }
export interface HistoryEntry { ts: number; file: string; hash: string; size: number; label?: string; added: number; removed: number }
export interface DiffLine { kind: "eq" | "add" | "del"; oldLine: number | null; newLine: number | null; text: string }
export interface GitFile { path: string; status: string; conflicted: boolean }
export interface GitStatus {
  isRepo: boolean; gitAvailable: boolean; branch: string; upstream: string | null; ahead: number; behind: number;
  files: GitFile[]; remotes: [string, string][]; userName: string; userEmail: string; ghAvailable: boolean;
}
export interface Commit { hash: string; author: string; date: string; subject: string }
export interface EditLock { host: string; user: string; since: number; heartbeat: number }
export interface CloudStatus { provider: string | null; conflicts: string[]; otherEditor: EditLock | null }
export interface CompatIssue { severity: "error" | "warning" | "info"; file: string | null; line: number | null; message: string; fix: string }
export interface CompatReport { issues: CompatIssue[]; fileCount: number; totalBytes: number; engine: string; mainFile: string; overleafCompilerSetting: string }
export interface PackageInfo { name: string; description: string; installed: boolean }
export interface ImportResult { installedFiles: string[]; target: string; notes: string[] }
export interface AiConfig { provider: string; model: string; baseUrl: string; effort: string; maxTokens: number }
export interface ChatMessage { role: "user" | "assistant"; content: string }
export interface AiDone { requestId: string; text: string; stopReason: string | null; error: string | null; model: string | null }
export interface ConvertReport { converter: string; warnings: string[] }
export interface DocxToolsInfo { pandocPath: string | null; pandocVersion: string | null }
export interface Paper { title: string; authors: string[]; year: string | null; venue: string; doi: string | null; arxiv: string | null; url: string | null; source: string }

export const api = {
  getSettings: () => invoke<Record<string, any>>("get_settings"),
  patchSettings: (patch: Record<string, any>) => invoke<Record<string, any>>("patch_settings", { patch }),
  envInfo: (refresh = false) => invoke<EnvInfo>("env_info", { refresh }),

  listProjects: () => invoke<ProjectInfo[]>("list_projects"),
  openProject: (path: string) => invoke<ProjectInfo>("open_project", { path }),
  closeProject: (path: string) => invoke<void>("close_project", { path }),
  updateProjectMeta: (path: string, meta: ProjectMeta) => invoke<ProjectInfo>("update_project_meta", { path, meta }),
  createProject: (name: string, templateId?: string, location?: string) => invoke<ProjectInfo>("create_project", { name, templateId, location }),
  listTemplates: () => invoke<TemplateInfo[]>("list_templates"),
  saveAsTemplate: (path: string, name: string, category: string, description: string) => invoke<string>("save_as_template", { path, name, category, description }),
  importTemplateZip: (zip: string) => invoke<string>("import_template_zip", { zip }),
  importZip: (zip: string) => invoke<ProjectInfo>("import_zip", { zip }),
  importFolder: (folder: string) => invoke<ProjectInfo>("import_folder", { folder }),
  exportZip: (path: string, dest: string, includePdf?: string | null, overwrite?: boolean) => invoke<number>("export_zip", { path, dest, includePdf, overwrite }),
  compatCheck: (path: string) => invoke<CompatReport>("compat_check", { path }),
  duplicateProject: (path: string, name: string) => invoke<ProjectInfo>("duplicate_project", { path, name }),
  renameProject: (path: string, name: string) => invoke<ProjectInfo>("rename_project", { path, name }),
  trashProject: (path: string) => invoke<void>("trash_project", { path }),
  forgetProject: (path: string) => invoke<void>("forget_project", { path }),

  fileTree: (path: string) => invoke<FileNode>("file_tree", { path }),
  readText: (path: string, file: string) => invoke<string>("read_text", { path, file }),
  readIndexFiles: (path: string, files: string[]) => invoke<(string | null)[]>("read_index_files", { path, files }),
  writeText: (path: string, file: string, content: string) => invoke<void>("write_text", { path, file, content }),
  readBinary: (path: string, file: string) => invoke<ArrayBuffer>("read_binary", { path, file }),
  writeBinary: (path: string, file: string, data: number[]) => invoke<void>("write_binary", { path, file, data }),
  createFile: (path: string, file: string, content?: string) => invoke<void>("create_file", { path, file, content }),
  createFolder: (path: string, folder: string) => invoke<void>("create_folder", { path, folder }),
  renamePath: (path: string, from: string, to: string) => invoke<void>("rename_path", { path, from, to }),
  deletePath: (path: string, file: string) => invoke<void>("delete_path", { path, file }),
  importPaths: (path: string, targetDir: string, sources: string[]) => invoke<string[]>("import_paths", { path, targetDir, sources }),
  /** Shows a folder in Explorer / Finder / the file manager (folders only). */
  openFolder: (path: string, within?: string) => invoke<void>("open_folder", { path, within }),

  compile: (path: string, options: CompileOptions) => invoke<CompileResult>("compile", { path, options }),
  cancelCompile: (path: string) => invoke<boolean>("cancel_compile", { path }),
  cleanBuild: (path: string) => invoke<void>("clean_build", { path }),
  /** Where a project compiles, and the user's own decision about it (null: follow the app setting). */
  sandboxProject: (path: string) => invoke<ProjectSandbox>("sandbox_project", { path }),
  sandboxSetProject: (path: string, choice: SandboxChoice | null) => invoke<ProjectSandbox>("sandbox_set_project", { path, choice }),
  readPdf: (file: string) => invoke<ArrayBuffer>("read_pdf", { file }),
  readBuildFile: (path: string, name: string) => invoke<ArrayBuffer>("read_build_file", { path, name }),
  copyFileOut: (src: string, dest: string, overwrite?: boolean) => invoke<void>("copy_file_out", { src, dest, overwrite }),
  synctexForward: (path: string, synctex: string, texCwd: string, file: string, line: number) =>
    invoke<PdfRect[]>("synctex_forward", { path, synctex, texCwd, file, line }),
  synctexInverse: (path: string, synctex: string, texCwd: string, page: number, x: number, y: number) =>
    invoke<InverseResult | null>("synctex_inverse", { path, synctex, texCwd, page, x, y }),

  /** With `project` (its folder), words of the project's bibliography count as correctly spelled. */
  lint: (text: string, options: LintOptions, project?: string | null) => invoke<LintDiagnostic[]>("lint", { text, options, project: project ?? null }),
  warmLinter: () => invoke<void>("warm_linter"),
  wordCount: (path: string, mainFile: string) => invoke<WordCount>("word_count", { path, mainFile }),
  searchProject: (path: string, query: string, regex: boolean, caseSensitive: boolean, wholeWord: boolean) =>
    invoke<SearchHit[]>("search_project", { path, query, regex, caseSensitive, wholeWord }),
  replaceProject: (path: string, query: string, replacement: string, regex: boolean, caseSensitive: boolean, wholeWord: boolean) =>
    invoke<number>("replace_project", { path, query, replacement, regex, caseSensitive, wholeWord }),

  historyList: (path: string, file?: string) => invoke<HistoryEntry[]>("history_list", { path, file }),
  historyGet: (path: string, hash: string) => invoke<string>("history_get", { path, hash }),
  historyDiff: (path: string, oldHash: string | null, newHash: string | null, file: string) =>
    invoke<DiffLine[]>("history_diff", { path, oldHash, newHash, file }),
  historyLabel: (path: string, label: string) => invoke<number>("history_label", { path, label }),
  historyCheckpoint: (path: string, file: string, label: string) => invoke<boolean>("history_checkpoint", { path, file, label }),
  docxTools: () => invoke<DocxToolsInfo>("docx_tools"),
  docxImport: (docx: string, location?: string) => invoke<{ project: ProjectInfo; report: ConvertReport }>("docx_import", { docx, location }),
  docxImportInto: (path: string, docx: string) => invoke<{ file: string; report: ConvertReport }>("docx_import_into", { path, docx }),
  docxExport: (path: string, out: string, overwrite?: boolean) => invoke<ConvertReport>("docx_export", { path, out, overwrite }),

  gitStatus: (path: string) => invoke<GitStatus>("git_status", { path }),
  gitAction: (path: string, action: string, arg?: string) => invoke<string>("git_action", { path, action, arg }),
  gitLog: (path: string) => invoke<Commit[]>("git_log", { path }),
  gitClone: (url: string) => invoke<ProjectInfo>("git_clone", { url }),
  cloudStatus: (path: string) => invoke<CloudStatus>("cloud_status", { path }),
  moveProjectTo: (path: string, destParent: string, copy: boolean) => invoke<ProjectInfo>("move_project_to", { path, destParent, copy }),

  pkgInstalled: (refresh = false) => invoke<PackageInfo[]>("pkg_installed", { refresh }),
  pkgSearch: (term: string) => invoke<PackageInfo[]>("pkg_search", { term }),
  pkgProvides: (file: string) => invoke<string[]>("pkg_provides", { file }),
  pkgInstall: (names: string[]) => invoke<string>("pkg_install", { names }),
  pkgUpdateAll: () => invoke<string>("pkg_update_all"),
  pkgImport: (sources: string[], scope: "project" | "global", project?: string) => invoke<ImportResult>("pkg_import", { sources, scope, project }),

  aiSetKey: (provider: string, key: string) => invoke<void>("ai_set_key", { provider, key }),
  aiHasKey: (provider: string) => invoke<boolean>("ai_has_key", { provider }),
  aiChat: (requestId: string, config: AiConfig, system: string, messages: ChatMessage[]) =>
    invoke<AiDone>("ai_chat", { requestId, config, system, messages }),
  aiCancel: (requestId: string) => invoke<void>("ai_cancel", { requestId }),
  papersSearch: (query: string) => invoke<Paper[]>("papers_search", { query }),
  paperBibtex: (doi: string | null, arxiv: string | null) => invoke<string>("paper_bibtex", { doi, arxiv }),
};

export function errMsg(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e) return String((e as any).message);
  return String(e);
}

// ------------------------------------------------------------------ accessories (TeX Live, Pandoc, Docker)

export type SetupKind = "tex" | "pandoc" | "docker";
export interface SetupTexStatus { found: boolean; kind: string | null; name: string | null; version: string | null; binDir: string | null; managed: boolean }
export interface SetupPandocStatus { found: boolean; path: string | null; version: string | null; managed: boolean }
export interface SetupStatus {
  os: "windows" | "macos" | "linux"; arch: string;
  tex: SetupTexStatus; pandoc: SetupPandocStatus;
  perlNeeded: boolean; perlFound: boolean; perlPath: string | null;
  /** Where new installs go: the TeX Live folder (TEXDIR) and the pandoc executable path. */
  installDirs: { texlive: string; pandoc: string; texliveCustom: boolean; pandocCustom: boolean; texliveWarning: string | null };
  freeSpace: number | null;
  texliveDirInUse: boolean;
  running: { tex: boolean; pandoc: boolean; docker: boolean };
}
export interface DockerStatus {
  state: "notInstalled" | "notRunning" | "noPermission" | "windowsContainers" | "remote" | "noImage" | "ready";
  path: string | null; version: string | null; image: string; imageBytes: number | null; tex: string | null; detail: string | null;
}
/** Payload of the `setup-progress` event. `percent` is 0–100 within the current phase. */
export interface SetupProgress {
  kind: SetupKind;
  phase: "download" | "extract" | "install" | "verify" | "done" | "error" | "cancelled";
  percent: number | null; message: string; logTail: string[];
  package: string | null; step: string | null; etaSecs: number | null;
}

export const setupApi = {
  status: () => invoke<SetupStatus>("setup_status"),
  /** Install into a `texlive` / `pandoc` folder inside `folder`; null restores the default folder. */
  chooseDir: (kind: SetupKind, folder: string | null) => invoke<SetupStatus>("setup_choose_dir", { kind, folder }),
  installPandoc: () => invoke<SetupPandocStatus>("setup_install_pandoc"),
  installTexlive: (scheme: "small" | "full") => invoke<SetupTexStatus>("setup_install_texlive", { scheme }),
  cancel: (kind: SetupKind) => invoke<boolean>("setup_cancel", { kind }),
  /** Can take many seconds while Docker is starting. */
  dockerStatus: () => invoke<DockerStatus>("docker_status"),
  /** Download the TeX Live image for the sandbox and select it. */
  pullImage: (image: string) => invoke<DockerStatus>("setup_pull_image", { image }),
};

// ------------------------------------------------------------------ in-app updates (src-tauri/src/updates.rs)

/** How this copy was installed, which decides how it updates ("unbundled": a development build). */
export type InstallKind = "nsis" | "msi" | "portable" | "app" | "appimage" | "deb" | "rpm" | "unbundled";
export interface UpdateInfo { currentVersion: string; installKind: InstallKind; canInstall: boolean; releasesPage: string }
export interface AvailableUpdate {
  version: string;
  /** RFC 3339 publication date. */
  date: string | null;
  /** What's new, as Markdown. */
  notes: string;
  /** Already downloaded and verified. */
  downloaded: boolean;
}
/** Payload of the `update-progress` event. */
export interface UpdateProgress { downloaded: number; total: number | null }

export const updatesApi = {
  info: () => invoke<UpdateInfo>("update_info"),
  /** null: this copy is up to date. */
  check: () => invoke<AvailableUpdate | null>("update_check"),
  /** Download and verify the update found by the last check (progress: `update-progress` events). */
  download: () => invoke<void>("update_download"),
  cancel: () => invoke<boolean>("update_cancel"),
  /** Install the downloaded update; VellTeX quits or restarts. Save open files first. */
  install: () => invoke<void>("update_install"),
};
