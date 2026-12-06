// Context-aware LaTeX autocompletion: commands, environments, \ref labels, \cite keys, packages, files.
import { autocompletion, snippet, snippetCompletion, type Completion, type CompletionContext, type CompletionResult } from "@codemirror/autocomplete";
import { latexCommands, latexEnvironments, packageNames, documentClasses } from "../data/latexCompletions";
import { index } from "./projectIndex";

const cmdOptions: Completion[] = latexCommands.map((c) => {
  const base = {
    label: c.label,
    detail: c.pkg ? `${c.detail ?? ""}  [${c.pkg}]`.trim() : c.detail,
    info: c.info,
    type: c.type ?? "function",
    boost: c.math ? -1 : 0,
  };
  return c.snippet ? snippetCompletion(c.snippet, base) : base;
});

const envOptions: Completion[] = latexEnvironments.map((e) => ({
  label: e.name,
  detail: e.pkg ? `${e.detail ?? "environment"}  [${e.pkg}]` : e.detail ?? "environment",
  type: "class",
  apply: (view, completion, from, to) => {
    // Replace `name` (and a following `}` if present) with a full environment snippet.
    // Snippet lines are re-indented by CodeMirror; a leading tab means "one indent unit deeper".
    const after = view.state.sliceDoc(to, to + 1);
    const end = after === "}" ? to + 1 : to;
    const body = (e.body ?? "${}").split("\n").map((l) => `\t${l}`).join("\n");
    const tmpl = `${e.name}}${e.args ?? ""}\n${body}\n\\end{${e.name}}`;
    snippet(tmpl)(view, completion, from, end);
  },
}));

const pkgOptions: Completion[] = packageNames.map((p) => ({ label: p.name, detail: p.detail, type: "namespace" }));
const classOptions: Completion[] = documentClasses.map((p) => ({ label: p.name, detail: p.detail, type: "type" }));

const REF_CMDS = /\\(ref|eqref|pageref|autoref|cref|Cref|vref|nameref|labelcref|hyperref\[)\*?\{([^}]*)$/;
const CITE_CMDS = /\\(cite[a-zA-Z]*|parencite|textcite|autocite|footcite|fullcite|smartcite|supercite|nocite|citet|citep|citealt|citealp|citeauthor|citeyear|Cite[a-zA-Z]*|Parencite|Textcite|Autocite)\*?(\[[^\]]*\]){0,2}\{([^}]*)$/;
const FILE_CMDS = /\\(input|include|subfile|includegraphics|includepdf|lstinputlisting|bibliography|addbibresource|import)(\[[^\]]*\])?\{([^}]*)$/;

function userCommandOptions(): Completion[] {
  return index.macros.map((m) => ({
    label: "\\" + m.name,
    detail: "user command",
    type: "variable",
    apply: m.args > 0 ? undefined : "\\" + m.name,
  }));
}

function latexSource(ctx: CompletionContext): CompletionResult | null {
  const line = ctx.state.doc.lineAt(ctx.pos);
  const before = line.text.slice(0, ctx.pos - line.from);
  // inside a comment? (handles `\\%` correctly)
  let bs = 0;
  for (let i = 0; i < before.length; i++) {
    if (before[i] === "\\") bs++;
    else if (before[i] === "%" && bs % 2 === 0) return null;
    else bs = 0;
  }

  // \begin{  /  \end{
  let m = /\\begin\{([^}]*)$/.exec(before);
  if (m) return { from: ctx.pos - m[1].length, options: envOptions, validFor: /^[\w*]*$/ };
  m = /\\end\{([^}]*)$/.exec(before);
  if (m) {
    const open = findOpenEnv(ctx.state.doc.sliceString(Math.max(0, ctx.pos - 20000), ctx.pos - m[0].length));
    const opts: Completion[] = open ? [{ label: open, type: "class", boost: 99, detail: "close environment" }] : [];
    return { from: ctx.pos - m[1].length, options: [...opts, ...envOptions.map((e) => ({ label: e.label, type: "class" }))], validFor: /^[\w*]*$/ };
  }
  m = REF_CMDS.exec(before);
  if (m) {
    const typed = m[2].split(",").pop() ?? "";
    return {
      from: ctx.pos - typed.length,
      options: index.labels.map((l) => ({ label: l.label, detail: `${l.file}:${l.line}`, info: l.context, type: "constant" })),
      validFor: /^[^,}\s]*$/,
    };
  }
  m = CITE_CMDS.exec(before);
  if (m) {
    const typed = m[3].split(",").pop()?.trimStart() ?? "";
    return {
      from: ctx.pos - typed.length,
      options: index.bib.map((b) => ({
        label: b.key,
        detail: [b.author.split(" and ")[0]?.split(",")[0], b.year].filter(Boolean).join(", "),
        info: b.title,
        type: "text",
      })),
      validFor: /^[^,}\s]*$/,
    };
  }
  m = /\\(usepackage|RequirePackage)(\[[^\]]*\])?\{([^}]*)$/.exec(before);
  if (m) {
    const typed = m[3].split(",").pop()?.trimStart() ?? "";
    return { from: ctx.pos - typed.length, options: pkgOptions, validFor: /^[\w-]*$/ };
  }
  m = /\\documentclass(\[[^\]]*\])?\{([^}]*)$/.exec(before);
  if (m) return { from: ctx.pos - m[2].length, options: classOptions, validFor: /^[\w-]*$/ };
  m = FILE_CMDS.exec(before);
  if (m) {
    const cmd = m[1];
    const typed = m[3].split(",").pop() ?? "";
    let files: string[];
    let strip = (f: string) => f;
    if (cmd === "includegraphics") {
      files = index.images;
    } else if (cmd === "bibliography") {
      files = index.bibFiles;
      strip = (f) => f.replace(/\.bib$/i, "");
    } else if (cmd === "addbibresource") {
      files = index.bibFiles;
    } else if (cmd === "includepdf") {
      files = index.files.filter((f) => /\.pdf$/i.test(f));
    } else if (cmd === "lstinputlisting") {
      files = index.files;
    } else {
      files = index.texFiles;
      strip = (f) => f.replace(/\.tex$/i, "");
    }
    return { from: ctx.pos - typed.length, options: files.map((f) => ({ label: strip(f), type: "variable" })), validFor: /^[^,}]*$/ };
  }
  // \command
  m = /\\[a-zA-Z@]*$/.exec(before);
  if (m && (m[0].length > 1 || ctx.explicit)) {
    return { from: ctx.pos - m[0].length, options: [...cmdOptions, ...userCommandOptions()], validFor: /^\\[a-zA-Z@]*$/ };
  }
  return null;
}

/** Name of the innermost environment still open before `text`'s end. */
export function findOpenEnv(text: string): string | null {
  const stack: string[] = [];
  const re = /\\(begin|end)\{([^}]+)\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text))) {
    if (m[1] === "begin") stack.push(m[2]);
    else {
      const i = stack.lastIndexOf(m[2]);
      if (i >= 0) stack.splice(i);
    }
  }
  return stack.length ? stack[stack.length - 1] : null;
}

export function latexCompletion() {
  return autocompletion({
    override: [latexSource],
    activateOnTyping: true,
    maxRenderedOptions: 80,
    icons: true,
    defaultKeymap: true,
  });
}
