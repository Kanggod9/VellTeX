//! Word equations (OMML, `m:oMath` / `m:oMathPara`) -> LaTeX math. Used by the reader.
//!
//! * [`omath_to_latex`] converts an `m:oMath` element to math-mode LaTeX (without `$`).
//! * [`omath_para_to_latex`] converts an `m:oMathPara` element to a complete display block
//!   (`\[ ... \]`, or `align*` / `gather*` for equation arrays and multi-line paragraphs).
//! * [`convert_str`] is a convenience wrapper that parses an XML snippet (tests, tools).
//!
//! The math packages needed by the output are `amsmath` and `amssymb`.

use roxmltree::Node;
use std::collections::HashSet;

const XML_OPTS: roxmltree::ParsingOptions = roxmltree::ParsingOptions {
    allow_dtd: false,
    nodes_limit: 2_000_000,
};
const MAX_WARNINGS: usize = 200;

/// The OMML namespace (transitional).
pub const M_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const M_NS_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/math";
const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn is_math_ns(n: Node) -> bool {
    matches!(n.tag_name().namespace(), Some(M_NS) | Some(M_NS_STRICT))
}

fn is_word_ns(n: Node) -> bool {
    matches!(n.tag_name().namespace(), Some(u) if u.ends_with("wordprocessingml/2006/main") || u.ends_with("/wordprocessingml/main"))
}

fn is_m(n: Node, name: &str) -> bool {
    n.is_element() && is_math_ns(n) && n.tag_name().name() == name
}

fn m_child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is_m(*c, name))
}

fn m_children<'a, 'i>(n: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> + 'a
where
    'i: 'a,
{
    n.children().filter(move |c| is_m(*c, name))
}

fn val<'a>(n: Node<'a, '_>) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == "val").map(|a| a.value())
}

/// `<m:xPr><m:prop m:val="..."/></m:xPr>` -> the element `prop`, if present.
fn pr<'a, 'i>(n: Node<'a, 'i>, pr_name: &str, prop: &str) -> Option<Node<'a, 'i>> {
    m_child(n, pr_name).and_then(|p| m_child(p, prop))
}

fn pr_val<'a>(n: Node<'a, '_>, pr_name: &str, prop: &str) -> Option<&'a str> {
    pr(n, pr_name, prop).and_then(val)
}

fn pr_on(n: Node, pr_name: &str, prop: &str) -> bool {
    match pr(n, pr_name, prop) {
        None => false,
        Some(e) => !matches!(val(e), Some("0") | Some("false") | Some("off")),
    }
}

/// Append `s` to `out`, inserting a space when `out` ends with a control word (`\alpha`) and `s`
/// starts with a letter (which would otherwise extend the control word).
pub(crate) fn push_tex(out: &mut String, s: &str) {
    if s.is_empty() {
        return;
    }
    if s.starts_with(|c: char| c.is_ascii_alphabetic()) && ends_with_control_word(out) {
        out.push(' ');
    }
    out.push_str(s);
}

fn ends_with_control_word(out: &str) -> bool {
    let b = out.as_bytes();
    let mut i = b.len();
    while i > 0 && b[i - 1].is_ascii_alphabetic() {
        i -= 1;
    }
    if i == b.len() || i == 0 || b[i - 1] != b'\\' {
        return false;
    }
    let mut n = 0;
    let mut j = i;
    while j > 0 && b[j - 1] == b'\\' {
        n += 1;
        j -= 1;
    }
    n % 2 == 1
}

/// LaTeX (math-mode) command for a Unicode symbol: Greek letters, operators, relations, arrows...
pub fn symbol(c: char) -> Option<&'static str> {
    Some(match c {
        // Greek lower case
        'α' => "\\alpha",
        'β' => "\\beta",
        'γ' => "\\gamma",
        'δ' => "\\delta",
        'ε' => "\\varepsilon",
        'ϵ' => "\\epsilon",
        'ζ' => "\\zeta",
        'η' => "\\eta",
        'θ' => "\\theta",
        'ϑ' => "\\vartheta",
        'ι' => "\\iota",
        'κ' => "\\kappa",
        'ϰ' => "\\varkappa",
        'λ' => "\\lambda",
        'μ' => "\\mu",
        'ν' => "\\nu",
        'ξ' => "\\xi",
        'ο' => "o",
        'π' => "\\pi",
        'ϖ' => "\\varpi",
        'ρ' => "\\rho",
        'ϱ' => "\\varrho",
        'σ' => "\\sigma",
        'ς' => "\\varsigma",
        'τ' => "\\tau",
        'υ' => "\\upsilon",
        'φ' => "\\varphi",
        'ϕ' => "\\phi",
        'χ' => "\\chi",
        'ψ' => "\\psi",
        'ω' => "\\omega",
        // Greek upper case
        'Α' => "A",
        'Β' => "B",
        'Γ' => "\\Gamma",
        'Δ' => "\\Delta",
        'Ε' => "E",
        'Ζ' => "Z",
        'Η' => "H",
        'Θ' | 'ϴ' => "\\Theta",
        'Ι' => "I",
        'Κ' => "K",
        'Λ' => "\\Lambda",
        'Μ' => "M",
        'Ν' => "N",
        'Ξ' => "\\Xi",
        'Ο' => "O",
        'Π' => "\\Pi",
        'Ρ' => "P",
        'Σ' => "\\Sigma",
        'Τ' => "T",
        'Υ' => "\\Upsilon",
        'Φ' => "\\Phi",
        'Χ' => "X",
        'Ψ' => "\\Psi",
        '\u{3A9}' | '\u{2126}' => "\\Omega",
        // binary operators
        '±' => "\\pm",
        '∓' => "\\mp",
        '×' => "\\times",
        '÷' => "\\div",
        '·' | '⋅' => "\\cdot",
        '∗' => "\\ast",
        '∘' => "\\circ",
        '∙' | '•' => "\\bullet",
        '⊕' => "\\oplus",
        '⊖' => "\\ominus",
        '⊗' => "\\otimes",
        '⊙' => "\\odot",
        '∪' => "\\cup",
        '∩' => "\\cap",
        '∧' => "\\wedge",
        '∨' => "\\vee",
        '∖' => "\\setminus",
        '†' => "\\dagger",
        '‡' => "\\ddagger",
        '⋆' | '★' => "\\star",
        '−' => "-",
        // relations
        '≤' => "\\leq",
        '≥' => "\\geq",
        '⩽' => "\\leqslant",
        '⩾' => "\\geqslant",
        '≠' => "\\neq",
        '≈' => "\\approx",
        '≡' => "\\equiv",
        '≢' => "\\not\\equiv",
        '≅' => "\\cong",
        '∼' => "\\sim",
        '≃' => "\\simeq",
        '≜' => "\\triangleq",
        '≔' => ":=",
        '∝' => "\\propto",
        '≪' => "\\ll",
        '≫' => "\\gg",
        '≺' => "\\prec",
        '≻' => "\\succ",
        '≼' => "\\preceq",
        '≽' => "\\succeq",
        '≲' => "\\lesssim",
        '≳' => "\\gtrsim",
        '∈' => "\\in",
        '∉' => "\\notin",
        '∋' => "\\ni",
        '⊂' => "\\subset",
        '⊃' => "\\supset",
        '⊆' => "\\subseteq",
        '⊇' => "\\supseteq",
        '⊊' => "\\subsetneq",
        '⊋' => "\\supsetneq",
        '⊄' => "\\not\\subset",
        '⊥' => "\\perp",
        '∥' => "\\parallel",
        '∦' => "\\nparallel",
        '∣' => "\\mid",
        '⊢' => "\\vdash",
        '⊨' => "\\models",
        '≐' => "\\doteq",
        // logic and sets
        '∀' => "\\forall",
        '∃' => "\\exists",
        '∄' => "\\nexists",
        '¬' => "\\neg",
        '∅' => "\\emptyset",
        '∴' => "\\therefore",
        '∵' => "\\because",
        // arrows
        '→' => "\\rightarrow",
        '←' => "\\leftarrow",
        '↔' => "\\leftrightarrow",
        '⇒' => "\\Rightarrow",
        '⇐' => "\\Leftarrow",
        '⇔' => "\\Leftrightarrow",
        '↦' => "\\mapsto",
        '↑' => "\\uparrow",
        '↓' => "\\downarrow",
        '↕' => "\\updownarrow",
        '⇑' => "\\Uparrow",
        '⇓' => "\\Downarrow",
        '⟶' => "\\longrightarrow",
        '⟵' => "\\longleftarrow",
        '⟹' => "\\Longrightarrow",
        '⟸' => "\\Longleftarrow",
        '⟺' => "\\Longleftrightarrow",
        '↗' => "\\nearrow",
        '↘' => "\\searrow",
        '↪' => "\\hookrightarrow",
        '⇀' => "\\rightharpoonup",
        '⇌' => "\\rightleftharpoons",
        // big operators (used outside m:nary)
        '∑' => "\\sum",
        '∏' => "\\prod",
        '∐' => "\\coprod",
        '∫' => "\\int",
        '∬' => "\\iint",
        '∭' => "\\iiint",
        '∮' | '∯' | '∰' => "\\oint",
        '⋃' => "\\bigcup",
        '⋂' => "\\bigcap",
        '⋁' => "\\bigvee",
        '⋀' => "\\bigwedge",
        '⨁' => "\\bigoplus",
        '⨂' => "\\bigotimes",
        '⨀' => "\\bigodot",
        '⨄' => "\\biguplus",
        // misc
        '∞' => "\\infty",
        '∂' => "\\partial",
        '∇' => "\\nabla",
        '√' => "\\surd",
        '∠' => "\\angle",
        '∡' => "\\measuredangle",
        '△' => "\\triangle",
        '□' => "\\square",
        '∎' | '■' => "\\blacksquare",
        '◊' => "\\lozenge",
        '…' => "\\ldots",
        '⋯' => "\\cdots",
        '⋮' => "\\vdots",
        '⋱' => "\\ddots",
        '′' => "'",
        '″' => "''",
        '‴' => "'''",
        '°' => "{}^{\\circ}",
        'ℏ' => "\\hbar",
        'ℓ' => "\\ell",
        '℘' => "\\wp",
        'ℵ' => "\\aleph",
        'ℑ' => "\\Im",
        'ℜ' => "\\Re",
        '⟨' | '〈' => "\\langle",
        '⟩' | '〉' => "\\rangle",
        '⌊' => "\\lfloor",
        '⌋' => "\\rfloor",
        '⌈' => "\\lceil",
        '⌉' => "\\rceil",
        '⟦' => "[\\![",
        '⟧' => "]\\!]",
        '‖' => "\\|",
        '✓' | '✔' => "\\checkmark",
        '♠' => "\\spadesuit",
        '♣' => "\\clubsuit",
        '♥' => "\\heartsuit",
        '♦' => "\\diamondsuit",
        '♭' => "\\flat",
        '♯' => "\\sharp",
        '♮' => "\\natural",
        '⊤' => "\\top",
        '⊣' => "\\dashv",
        _ => return None,
    })
}

/// Unicode "mathematical alphanumeric symbols" (𝐱, 𝑥, ℝ, 𝔤 ...) -> LaTeX.
fn math_alnum(c: char) -> Option<String> {
    let cp = c as u32;
    let wrap = |cmd: &str, inner: String| {
        if cmd.is_empty() {
            inner
        } else {
            format!("{cmd}{{{inner}}}")
        }
    };
    if (0x1D400..=0x1D6A3).contains(&cp) {
        let idx = cp - 0x1D400;
        let style = idx / 52;
        let k = idx % 52;
        let is_upper = k < 26;
        let letter = if is_upper { (b'A' + k as u8) as char } else { (b'a' + (k - 26) as u8) as char };
        let cmd = match style {
            0 => "\\mathbf",
            1 => "",
            2 => "\\boldsymbol",
            3 => if is_upper { "\\mathcal" } else { "" },
            4 => if is_upper { "\\mathcal" } else { "\\boldsymbol" },
            5 | 7 => "\\mathfrak",
            6 => if is_upper { "\\mathbb" } else { "\\mathbf" },
            8 | 10 => "\\mathsf",
            9 | 11 => "\\mathsf",
            _ => "\\mathtt",
        };
        return Some(wrap(cmd, letter.to_string()));
    }
    if (0x1D6A8..=0x1D7C9).contains(&cp) {
        let idx = cp - 0x1D6A8;
        let style = idx / 58;
        let k = idx % 58;
        let base: Option<char> = match k {
            17 => Some('Θ'),
            0..=24 => char::from_u32(0x391 + k),
            25 => Some('∇'),
            26..=50 => char::from_u32(0x3B1 + (k - 26)),
            51 => Some('∂'),
            52 => Some('ϵ'),
            53 => Some('ϑ'),
            54 => Some('ϰ'),
            55 => Some('ϕ'),
            56 => Some('ϱ'),
            _ => Some('ϖ'),
        };
        let s = symbol(base?)?.to_string();
        return Some(if style == 1 {
            s
        } else if s.starts_with('\\') {
            wrap("\\boldsymbol", s)
        } else if style == 0 || style == 3 {
            wrap("\\mathbf", s)
        } else {
            wrap("\\boldsymbol", s)
        });
    }
    if (0x1D7CE..=0x1D7FF).contains(&cp) {
        let idx = cp - 0x1D7CE;
        let digit = ((b'0' + (idx % 10) as u8) as char).to_string();
        let cmd = match idx / 10 {
            0 | 1 => "\\mathbf",
            2 | 3 => "\\mathsf",
            _ => "\\mathtt",
        };
        return Some(wrap(cmd, digit));
    }
    let (cmd, l) = match c {
        'ℂ' => ("\\mathbb", 'C'),
        'ℍ' => ("\\mathbb", 'H'),
        'ℕ' => ("\\mathbb", 'N'),
        'ℙ' => ("\\mathbb", 'P'),
        'ℚ' => ("\\mathbb", 'Q'),
        'ℝ' => ("\\mathbb", 'R'),
        'ℤ' => ("\\mathbb", 'Z'),
        'ℬ' => ("\\mathcal", 'B'),
        'ℰ' => ("\\mathcal", 'E'),
        'ℱ' => ("\\mathcal", 'F'),
        'ℋ' => ("\\mathcal", 'H'),
        'ℐ' => ("\\mathcal", 'I'),
        'ℒ' => ("\\mathcal", 'L'),
        'ℳ' => ("\\mathcal", 'M'),
        'ℛ' => ("\\mathcal", 'R'),
        'ℯ' => ("", 'e'),
        'ℊ' => ("", 'g'),
        'ℴ' => ("", 'o'),
        'ℎ' => ("", 'h'),
        'ℭ' => ("\\mathfrak", 'C'),
        'ℌ' => ("\\mathfrak", 'H'),
        'ℨ' => ("\\mathfrak", 'Z'),
        _ => return None,
    };
    Some(wrap(cmd, l.to_string()))
}

const FUNCTIONS: &[&str] = &[
    "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh",
    "coth", "log", "ln", "lg", "exp", "lim", "liminf", "limsup", "max", "min", "sup", "inf", "det",
    "dim", "ker", "gcd", "hom", "arg", "deg", "Pr",
];

fn function_command(word: &str) -> Option<String> {
    if FUNCTIONS.contains(&word) {
        Some(format!("\\{word}"))
    } else if word == "mod" {
        Some("\\bmod".into())
    } else {
        None
    }
}

/// True LaTeX extensible single delimiters accepted directly after `\left`, `\middle`, `\right`.
fn delim_tok(s: &str) -> Option<&'static str> {
    Some(match s {
        "" => ".",
        "(" => "(",
        ")" => ")",
        "[" => "[",
        "]" => "]",
        "{" => "\\{",
        "}" => "\\}",
        "|" | "∣" => "|",
        "‖" | "∥" => "\\|",
        "⟨" | "〈" | "<" => "\\langle",
        "⟩" | "〉" | ">" => "\\rangle",
        "⌊" => "\\lfloor",
        "⌋" => "\\rfloor",
        "⌈" => "\\lceil",
        "⌉" => "\\rceil",
        "/" => "/",
        "\\" => "\\backslash",
        "↑" => "\\uparrow",
        "↓" => "\\downarrow",
        "↕" => "\\updownarrow",
        "⇑" => "\\Uparrow",
        "⇓" => "\\Downarrow",
        "⇕" => "\\Updownarrow",
        _ => return None,
    })
}

fn is_right_delim_token(after: &str) -> bool {
    matches!(
        after,
        "." | "("
            | ")"
            | "["
            | "]"
            | "|"
            | "/"
            | "\\{"
            | "\\}"
            | "\\|"
            | "\\langle"
            | "\\rangle"
            | "\\lfloor"
            | "\\rfloor"
            | "\\lceil"
            | "\\rceil"
            | "\\backslash"
            | "\\uparrow"
            | "\\downarrow"
            | "\\updownarrow"
            | "\\Uparrow"
            | "\\Downarrow"
            | "\\Updownarrow"
    )
}

/// Join LaTeX rows separated by a `\\` separator, guarding any subsequent row starting with `[`
/// or `*` with `{}` so `\\` does not misread it as an optional vertical space or star form.
pub(crate) fn join_tex_rows(rows: &[String], sep: &str) -> String {
    let mut out = String::new();
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            out.push_str(sep);
            if row.trim_start().starts_with(['[', '*']) {
                out.push_str("{}");
            }
        }
        out.push_str(row);
    }
    out
}

fn opt_bracket_safe(s: &str) -> String {
    if s.contains(']') {
        format!("{{{s}}}")
    } else {
        s.to_string()
    }
}

fn is_exact_cmd_group(s: &str, cmd: &str) -> bool {
    if let Some(rest) = s.strip_prefix(cmd) {
        rest.starts_with('{') && group_end(rest, 0) == Some(rest.len() - 1)
    } else {
        false
    }
}

/// Is `s` a single "atom" that can take a sub/superscript without extra braces?
fn is_atom(s: &str) -> bool {
    let s = s.trim();
    let n = s.chars().count();
    if n == 1 {
        return !matches!(s, "'" | "^" | "_" | "{" | "}" | "\\");
    }
    if n == 0 {
        return false;
    }
    let b = s.as_bytes();
    if b[0] == b'\\' && b[1..].iter().all(|c| c.is_ascii_alphabetic()) {
        return true;
    }
    // \cmd{...} with one balanced group
    if b[0] == b'\\' {
        let name_end = 1 + b[1..].iter().take_while(|c| c.is_ascii_alphabetic()).count();
        if name_end > 1 && name_end < b.len() && b[name_end] == b'{' && group_end(s, name_end) == Some(b.len() - 1) {
            return true;
        }
        if s.starts_with("\\left") && s.matches("\\left").count() == 1 {
            if let Some(pos) = s.rfind("\\right") {
                let after = &s[pos + 6..];
                return is_right_delim_token(after);
            }
        }
    }
    if b[0] == b'{' && group_end(s, 0) == Some(b.len() - 1) {
        return true;
    }
    false
}

/// Index of the `}` matching the `{` at byte `open`.
fn group_end(s: &str, open: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn base(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        "{}".into()
    } else if is_atom(s) {
        s.to_string()
    } else {
        format!("{{{s}}}")
    }
}

/// Escape text for `\text{...}` inside math.
fn text_escape(s: &str) -> String {
    let mut out = String::new();
    let mut prev = ' ';
    crate::reader::escape_text_into(s, &mut out, &mut prev);
    out
}

enum WarnSeen<'w> {
    Borrowed(&'w mut HashSet<String>),
    Lazy(Option<HashSet<String>>),
}

struct Conv<'w> {
    warnings: &'w mut Vec<String>,
    seen: WarnSeen<'w>,
    eqarr: u32,
    fname: u32,
    amp: bool,
    row_amps: usize,
    depth: u32,
}

impl<'w> Conv<'w> {
    fn warn(&mut self, msg: String) {
        if self.warnings.len() >= MAX_WARNINGS {
            return;
        }
        let inserted = match &mut self.seen {
            WarnSeen::Borrowed(set) => set.insert(msg.clone()),
            WarnSeen::Lazy(opt) => {
                let set = opt.get_or_insert_with(|| self.warnings.iter().cloned().collect());
                set.insert(msg.clone())
            }
        };
        if inserted {
            self.warnings.push(msg);
        }
    }

    fn children(&mut self, n: Node) -> String {
        let mut out = String::new();
        for c in n.children().filter(|c| c.is_element()) {
            let s = self.conv(c);
            push_tex(&mut out, &s);
        }
        out
    }

    /// Convert the argument element `name` (e.g. `m:e`, `m:num`) of `n`.
    fn arg(&mut self, n: Node, name: &str) -> String {
        match m_child(n, name) {
            Some(c) => self.children(c).trim().to_string(),
            None => String::new(),
        }
    }

    fn conv(&mut self, n: Node) -> String {
        if self.depth > 150 {
            self.warn("An equation is nested too deeply; part of it was skipped.".into());
            return String::new();
        }
        self.depth += 1;
        let s = self.conv_inner(n);
        self.depth -= 1;
        s
    }

    fn conv_inner(&mut self, n: Node) -> String {
        let name = n.tag_name().name();
        if is_math_ns(n) {
            return match name {
                "r" => self.run(n),
                "e" | "num" | "den" | "sub" | "sup" | "deg" | "lim" | "oMath" => self.children(n).trim().to_string(),
                "fName" => {
                    self.fname += 1;
                    let s = self.children(n).trim().to_string();
                    self.fname -= 1;
                    s
                }
                "f" => self.frac(n),
                "sSup" => format!("{}^{{{}}}", base(&self.arg(n, "e")), self.arg(n, "sup")),
                "sSub" => format!("{}_{{{}}}", base(&self.arg(n, "e")), self.arg(n, "sub")),
                "sSubSup" => format!(
                    "{}_{{{}}}^{{{}}}",
                    base(&self.arg(n, "e")),
                    self.arg(n, "sub"),
                    self.arg(n, "sup")
                ),
                "sPre" => {
                    let (sub, sup, e) = (self.arg(n, "sub"), self.arg(n, "sup"), self.arg(n, "e"));
                    let mut s = String::from("{}");
                    if !sub.is_empty() {
                        s.push_str(&format!("_{{{sub}}}"));
                    }
                    if !sup.is_empty() {
                        s.push_str(&format!("^{{{sup}}}"));
                    }
                    push_tex(&mut s, &e);
                    s
                }
                "rad" => {
                    let deg = self.arg(n, "deg");
                    let e = self.arg(n, "e");
                    if pr_on(n, "radPr", "degHide") || deg.is_empty() {
                        format!("\\sqrt{{{e}}}")
                    } else {
                        format!("\\sqrt[{}]{{{e}}}", opt_bracket_safe(&deg))
                    }
                }
                "nary" => self.nary(n),
                "d" => self.delimiter(n),
                "func" => {
                    let f = match m_child(n, "fName") {
                        Some(f) => self.conv(f),
                        None => String::new(),
                    };
                    let e = self.arg(n, "e");
                    let mut s = f;
                    if !s.is_empty() && !e.is_empty() && !e.starts_with('\\') && !e.starts_with('(') && !e.starts_with('[') {
                        s.push(' ');
                    }
                    push_tex(&mut s, &e);
                    s
                }
                "limLow" => {
                    let e = self.arg(n, "e");
                    match lim_text(n).as_str() {
                        "\u{23DF}" | "\u{FE38}" => return format!("\\underbrace{{{e}}}"),
                        "_" | "\u{0332}" | "\u{2581}" => return format!("\\underline{{{e}}}"),
                        _ => {}
                    }
                    let lim = self.arg(n, "lim");
                    if is_operator_like(&e) || is_exact_cmd_group(e.trim(), "\\underbrace") {
                        format!("{e}_{{{lim}}}")
                    } else {
                        format!("\\underset{{{lim}}}{{{e}}}")
                    }
                }
                "limUpp" => {
                    let e = self.arg(n, "e");
                    match lim_text(n).as_str() {
                        "\u{23DE}" | "\u{FE37}" => return format!("\\overbrace{{{e}}}"),
                        "\u{203E}" | "\u{00AF}" | "\u{0305}" => return format!("\\overline{{{e}}}"),
                        "\u{2192}" | "\u{20D7}" => return format!("\\overrightarrow{{{e}}}"),
                        _ => {}
                    }
                    let lim = self.arg(n, "lim");
                    if is_operator_like(&e) || is_exact_cmd_group(e.trim(), "\\overbrace") {
                        format!("{e}^{{{lim}}}")
                    } else {
                        format!("\\overset{{{lim}}}{{{e}}}")
                    }
                }
                "acc" => self.accent(n),
                "bar" => {
                    let e = self.arg(n, "e");
                    if pr_val(n, "barPr", "pos") == Some("bot") {
                        format!("\\underline{{{e}}}")
                    } else {
                        format!("\\overline{{{e}}}")
                    }
                }
                "groupChr" => self.group_chr(n),
                "m" => format!("\\begin{{matrix}}\n{}\n\\end{{matrix}}", self.matrix_rows(n)),
                "eqArr" => {
                    let (rows, amp, _) = self.eq_rows(n);
                    let env = if amp { "aligned" } else { "gathered" };
                    let mut body = join_tex_rows(&rows, " \\\\\n");
                    if body.trim_start().starts_with('[') {
                        body.insert_str(0, "{}");
                    }
                    format!("\\begin{{{env}}}\n{body}\n\\end{{{env}}}")
                }
                "box" => self.arg(n, "e"),
                "borderBox" => format!("\\boxed{{{}}}", self.arg(n, "e")),
                "phant" => {
                    let e = self.arg(n, "e");
                    let show = match pr(n, "phantPr", "show") {
                        None => true,
                        Some(p) => !matches!(val(p), Some("0") | Some("off") | Some("false")),
                    };
                    if show {
                        e
                    } else {
                        format!("\\phantom{{{e}}}")
                    }
                }
                "oMathPara" => {
                    let mut rows = vec![];
                    for m in m_children(n, "oMath") {
                        rows.push(self.children(m).trim().to_string());
                    }
                    join_tex_rows(&rows, " \\\\ ")
                }
                "t" => self.math_text(n.text().unwrap_or(""), None, None),
                x if x.ends_with("Pr") => String::new(),
                other => {
                    self.warn(format!("Equation element m:{other} is not supported; its content was kept as plain math."));
                    self.children(n)
                }
            };
        }
        if is_word_ns(n) {
            return match name {
                "r" => self.run(n),
                "ins" | "moveTo" | "smartTag" | "customXml" | "sdt" | "sdtContent" | "hyperlink" | "fldSimple" => self.children(n),
                _ => String::new(),
            };
        }
        if name == "AlternateContent" {
            if let Some(ch) = n.children().find(|c| c.is_element() && c.tag_name().name() == "Choice") {
                return self.children(ch);
            }
            if let Some(fb) = n.children().find(|c| c.is_element() && c.tag_name().name() == "Fallback") {
                return self.children(fb);
            }
        }
        String::new()
    }

    fn run(&mut self, r: Node) -> String {
        let rpr = m_child(r, "rPr");
        let sty = rpr.and_then(|p| m_child(p, "sty")).and_then(val);
        let scr = rpr.and_then(|p| m_child(p, "scr")).and_then(val);
        let nor = rpr
            .and_then(|p| m_child(p, "nor"))
            .map(|e| !matches!(val(e), Some("0") | Some("off") | Some("false")))
            .unwrap_or(false);
        let mut text = String::new();
        for c in r.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "t" => text.push_str(c.text().unwrap_or("")),
                "tab" => text.push(' '),
                _ => {}
            }
        }
        if text.is_empty() {
            return String::new();
        }
        if nor {
            return format!("\\text{{{}}}", text_escape(&text));
        }
        self.math_text(&text, sty, scr)
    }

    fn math_text(&mut self, text: &str, sty: Option<&str>, scr: Option<&str>) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::new();
        let styled_cmd: Option<&str> = match scr {
            Some("double-struck") => Some("\\mathbb"),
            Some("script") => Some("\\mathcal"),
            Some("fraktur") => Some("\\mathfrak"),
            Some("sans-serif") => Some("\\mathsf"),
            Some("monospace") => Some("\\mathtt"),
            _ => match sty {
                Some("b") => Some("\\mathbf"),
                Some("bi") => Some("\\boldsymbol"),
                Some("p") => Some("plain"),
                _ => None,
            },
        };
        let bold = matches!(sty, Some("b") | Some("bi"));
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c.is_ascii_alphanumeric() && (styled_cmd.is_some() || (self.fname > 0 && c.is_ascii_alphabetic())) {
                let mut j = i;
                while j < chars.len() && chars[j].is_ascii_alphanumeric() {
                    j += 1;
                }
                let word: String = chars[i..j].iter().collect();
                let piece = match styled_cmd {
                    Some("plain") | None => {
                        if word.chars().all(|c| c.is_ascii_digit()) {
                            word.clone()
                        } else if let Some(f) = function_command(&word) {
                            f
                        } else if self.fname > 0 && word.chars().count() > 1 {
                            format!("\\operatorname{{{word}}}")
                        } else if styled_cmd.is_none() {
                            word.clone()
                        } else {
                            format!("\\mathrm{{{word}}}")
                        }
                    }
                    Some(cmd @ ("\\mathbb" | "\\mathcal")) => {
                        let fallback = if cmd == "\\mathbb" {
                            Some("\\mathbf")
                        } else if bold {
                            Some("\\boldsymbol")
                        } else {
                            None
                        };
                        let mut res = String::new();
                        let wchars: Vec<char> = word.chars().collect();
                        let mut k = 0;
                        while k < wchars.len() {
                            let up = wchars[k].is_ascii_uppercase();
                            let mut m = k;
                            while m < wchars.len() && wchars[m].is_ascii_uppercase() == up {
                                m += 1;
                            }
                            let chunk: String = wchars[k..m].iter().collect();
                            if up {
                                push_tex(&mut res, &format!("{cmd}{{{chunk}}}"));
                            } else if let Some(fb) = fallback {
                                push_tex(&mut res, &format!("{fb}{{{chunk}}}"));
                            } else {
                                push_tex(&mut res, &chunk);
                            }
                            k = m;
                        }
                        res
                    }
                    Some(cmd) => format!("{cmd}{{{word}}}"),
                };
                push_tex(&mut out, &piece);
                i = j;
                continue;
            }
            let s = self.math_char(c);
            let is_greek_or_diff = ('α'..='ω').contains(&c)
                || ('Α'..='Ω').contains(&c)
                || matches!(c, 'ϵ' | 'ϑ' | 'ϰ' | 'ϕ' | 'ϱ' | 'ϖ' | 'ϴ' | '\u{2126}' | '∇' | '∂');
            if bold && is_greek_or_diff {
                if s.starts_with('\\') {
                    push_tex(&mut out, &format!("\\boldsymbol{{{s}}}"));
                } else {
                    let cmd = if sty == Some("bi") { "\\boldsymbol" } else { "\\mathbf" };
                    push_tex(&mut out, &format!("{cmd}{{{s}}}"));
                }
            } else {
                push_tex(&mut out, &s);
            }
            i += 1;
        }
        out
    }

    fn math_char(&mut self, c: char) -> String {
        match c {
            '{' => "\\{".into(),
            '}' => "\\}".into(),
            '#' => "\\#".into(),
            '%' => "\\%".into(),
            '$' => "\\$".into(),
            '_' => "\\_".into(),
            '&' => {
                if self.eqarr > 0 {
                    self.amp = true;
                    self.row_amps += 1;
                    "&".into()
                } else {
                    "\\&".into()
                }
            }
            '\\' => "\\backslash ".into(),
            '~' => "\\sim ".into(),
            '^' => "\\wedge ".into(),
            '\u{a0}' => "~".into(),
            '\u{2061}'..='\u{2064}' | '\u{200B}' | '\u{FEFF}' => String::new(),
            '\u{2006}' | '\u{2008}' | '\u{2009}' | '\u{200A}' | '\u{202F}' => "\\,".into(),
            '\u{2005}' | '\u{205F}' => "\\:".into(),
            '\u{2004}' => "\\;".into(),
            '\u{2000}' | '\u{2002}' | '\u{2007}' => "\\enspace ".into(),
            '\u{2001}' | '\u{2003}' | '\u{3000}' => "\\quad ".into(),
            c if c.is_control() => String::new(),
            c if c.is_ascii() => c.to_string(),
            c => {
                if let Some(s) = symbol(c) {
                    s.to_string()
                } else if let Some(s) = math_alnum(c) {
                    s
                } else {
                    format!("\\text{{{}}}", text_escape(&c.to_string()))
                }
            }
        }
    }

    fn frac(&mut self, n: Node) -> String {
        let num = self.arg(n, "num");
        let den = self.arg(n, "den");
        match pr_val(n, "fPr", "type") {
            Some("lin") => format!("{}/{}", base(&num), base(&den)),
            Some("skw") => format!("{{}}^{{{num}}}\\!/_{{{den}}}"),
            Some("noBar") => format!("\\genfrac{{}}{{}}{{0pt}}{{}}{{{num}}}{{{den}}}"),
            _ => format!("\\frac{{{num}}}{{{den}}}"),
        }
    }

    fn nary(&mut self, n: Node) -> String {
        let chr = pr_val(n, "naryPr", "chr").unwrap_or("∫");
        let op: String = match chr {
            "∑" => "\\sum".into(),
            "∏" => "\\prod".into(),
            "∐" => "\\coprod".into(),
            "∫" | "" => "\\int".into(),
            "∬" => "\\iint".into(),
            "∭" => "\\iiint".into(),
            "∮" | "∯" | "∰" => "\\oint".into(),
            "⋃" => "\\bigcup".into(),
            "⋂" => "\\bigcap".into(),
            "⋁" => "\\bigvee".into(),
            "⋀" => "\\bigwedge".into(),
            "⨁" => "\\bigoplus".into(),
            "⨂" => "\\bigotimes".into(),
            "⨀" => "\\bigodot".into(),
            "⨄" => "\\biguplus".into(),
            other => {
                let mut inner = String::new();
                for ch in other.chars() {
                    let t = self.math_char(ch);
                    push_tex(&mut inner, &t);
                }
                format!("\\mathop{{{inner}}}")
            }
        };
        let is_int = op.contains("int");
        let mut s = op;
        if is_int && pr_val(n, "naryPr", "limLoc") == Some("undOvr") {
            s.push_str("\\limits");
        }
        let sub = if pr_on(n, "naryPr", "subHide") { String::new() } else { self.arg(n, "sub") };
        let sup = if pr_on(n, "naryPr", "supHide") { String::new() } else { self.arg(n, "sup") };
        if !sub.is_empty() {
            s.push_str(&format!("_{{{sub}}}"));
        }
        if !sup.is_empty() {
            s.push_str(&format!("^{{{sup}}}"));
        }
        let e = self.arg(n, "e");
        if !e.is_empty() {
            s.push(' ');
            s.push_str(&e);
        }
        s
    }

    fn non_delim_tex(&mut self, s: &str) -> String {
        match s {
            "" => String::new(),
            "⟦" => "[\\![".into(),
            "⟧" => "]\\!]".into(),
            other => self.math_text(other, None, None),
        }
    }

    fn delimiter(&mut self, n: Node) -> String {
        let beg = match pr(n, "dPr", "begChr") {
            Some(p) => val(p).unwrap_or("(").to_string(),
            None => "(".into(),
        };
        let end = match pr(n, "dPr", "endChr") {
            Some(p) => val(p).unwrap_or(")").to_string(),
            None => ")".into(),
        };
        let sep = pr_val(n, "dPr", "sepChr").unwrap_or("|").to_string();
        let es: Vec<Node> = m_children(n, "e").collect();
        if es.len() == 1 {
            let sig: Vec<Node> = es[0]
                .children()
                .filter(|c| is_content_node(*c))
                .collect();
            if sig.len() == 1 && is_m(sig[0], "m") {
                if beg == "{" && end.is_empty() {
                    let max_cols = m_children(sig[0], "mr").map(|mr| m_children(mr, "e").count()).max().unwrap_or(0);
                    let rows = self.matrix_rows(sig[0]);
                    if max_cols <= 2 {
                        return format!("\\begin{{cases}}\n{rows}\n\\end{{cases}}");
                    }
                    let cols = "l".repeat(max_cols);
                    return format!("\\left\\{{\\begin{{array}}{{{cols}}}\n{rows}\n\\end{{array}}\\right.");
                }
                let env = match (beg.as_str(), end.as_str()) {
                    ("(", ")") => Some("pmatrix"),
                    ("[", "]") => Some("bmatrix"),
                    ("{", "}") => Some("Bmatrix"),
                    ("|" | "∣", "|" | "∣") => Some("vmatrix"),
                    ("‖" | "∥", "‖" | "∥") => Some("Vmatrix"),
                    _ => None,
                };
                if let Some(env) = env {
                    return format!("\\begin{{{env}}}\n{}\n\\end{{{env}}}", self.matrix_rows(sig[0]));
                }
            }
            if sig.len() == 1 && is_m(sig[0], "f") && pr_val(sig[0], "fPr", "type") == Some("noBar") && beg == "(" && end == ")" {
                return format!("\\binom{{{}}}{{{}}}", self.arg(sig[0], "num"), self.arg(sig[0], "den"));
            }
            if sig.len() == 1 && is_m(sig[0], "eqArr") && beg == "{" && end.is_empty() {
                let (rows, _, max_amps) = self.eq_rows(sig[0]);
                let body = join_tex_rows(&rows, " \\\\\n");
                if max_amps <= 1 {
                    return format!("\\begin{{cases}}\n{body}\n\\end{{cases}}");
                }
                let cols = "l".repeat(max_amps + 1);
                return format!("\\left\\{{\\begin{{array}}{{{cols}}}\n{body}\n\\end{{array}}\\right.");
            }
        }
        let parts: Vec<String> = es.iter().map(|e| self.children(*e).trim().to_string()).collect();
        let beg_d = delim_tok(&beg);
        let end_d = delim_tok(&end);
        let sep_is_delim = !sep.is_empty() && delim_tok(&sep).is_some();
        let sep_needs_middle = parts.len() > 1 && sep_is_delim;

        let (prefix, suffix, has_left_right) = if beg == "⟦" && end == "⟧" {
            ("\\left[\\!\\left[".to_string(), "\\right]\\!\\right]".to_string(), true)
        } else if beg_d.is_none() && end.is_empty() && !sep_needs_middle {
            (self.non_delim_tex(&beg), String::new(), false)
        } else if end_d.is_none() && beg.is_empty() && !sep_needs_middle {
            (String::new(), self.non_delim_tex(&end), false)
        } else if beg_d.is_none() && end_d.is_none() && !sep_needs_middle {
            (self.non_delim_tex(&beg), self.non_delim_tex(&end), false)
        } else {
            let p = match beg_d {
                Some(b) => format!("\\left{b}"),
                None => format!("{}\\left.", self.non_delim_tex(&beg)),
            };
            let q = match end_d {
                Some(e) => format!("\\right{e}"),
                None => format!("\\right.{}", self.non_delim_tex(&end)),
            };
            (p, q, true)
        };

        let mut s = prefix;
        for (i, p) in parts.iter().enumerate() {
            if i > 0 && !sep.is_empty() {
                if let Some(dsep) = delim_tok(&sep) {
                    if has_left_right {
                        push_tex(&mut s, "\\middle");
                        s.push_str(dsep);
                    } else {
                        push_tex(&mut s, dsep);
                    }
                } else if sep == "," {
                    s.push_str(", ");
                } else if sep == ";" {
                    s.push_str("; ");
                } else {
                    let st = self.non_delim_tex(&sep);
                    push_tex(&mut s, &st);
                }
            }
            if ends_with_control_word(&s) && !p.is_empty() && !p.starts_with('\\') {
                s.push(' ');
            }
            push_tex(&mut s, p);
        }
        if !suffix.is_empty() {
            push_tex(&mut s, &suffix);
        }
        s
    }

    fn accent(&mut self, n: Node) -> String {
        let chr = pr_val(n, "accPr", "chr").unwrap_or("\u{0302}");
        let e = self.arg(n, "e");
        let single = e.chars().count() == 1 || (e.starts_with('\\') && e[1..].chars().all(|c| c.is_ascii_alphabetic()));
        let cmd = match chr {
            "\u{0302}" | "^" | "ˆ" => {
                if single {
                    "\\hat"
                } else {
                    "\\widehat"
                }
            }
            "\u{0303}" | "~" | "˜" => {
                if single {
                    "\\tilde"
                } else {
                    "\\widetilde"
                }
            }
            "\u{0304}" | "\u{0305}" | "¯" | "‾" => {
                if single {
                    "\\bar"
                } else {
                    "\\overline"
                }
            }
            "\u{0307}" | "˙" => "\\dot",
            "\u{0308}" | "¨" => "\\ddot",
            "\u{20DB}" => "\\dddot",
            "\u{20D7}" | "→" => {
                if single {
                    "\\vec"
                } else {
                    "\\overrightarrow"
                }
            }
            "\u{20D6}" | "←" => "\\overleftarrow",
            "\u{20E1}" | "↔" => "\\overleftrightarrow",
            "\u{0301}" | "´" => "\\acute",
            "\u{0300}" | "`" => "\\grave",
            "\u{0306}" | "˘" => "\\breve",
            "\u{030C}" | "ˇ" => "\\check",
            "\u{030A}" | "˚" => "\\mathring",
            other => {
                self.warn(format!("Equation accent U+{:04X} is not supported; a hat was used.", other.chars().next().map(|c| c as u32).unwrap_or(0)));
                "\\hat"
            }
        };
        format!("{cmd}{{{e}}}")
    }

    fn group_chr(&mut self, n: Node) -> String {
        let chr = pr_val(n, "groupChrPr", "chr").unwrap_or("\u{23DF}");
        let pos = pr_val(n, "groupChrPr", "pos").unwrap_or("bot");
        let e = self.arg(n, "e");
        match (chr, pos) {
            ("\u{23DF}", _) => format!("\\underbrace{{{e}}}"),
            ("\u{23DE}", _) => format!("\\overbrace{{{e}}}"),
            ("→" | "⟶", "bot") => format!("\\xrightarrow{{{e}}}"),
            ("→" | "⟶", _) => format!("\\xrightarrow[{}]{{}}", opt_bracket_safe(&e)),
            ("←" | "⟵", "bot") => format!("\\xleftarrow{{{e}}}"),
            ("←" | "⟵", _) => format!("\\xleftarrow[{}]{{}}", opt_bracket_safe(&e)),
            (c, p) => {
                let mut sym = String::new();
                for ch in c.chars() {
                    let t = self.math_char(ch);
                    push_tex(&mut sym, &t);
                }
                if p == "top" {
                    format!("\\overset{{{sym}}}{{{e}}}")
                } else {
                    format!("\\underset{{{sym}}}{{{e}}}")
                }
            }
        }
    }

    fn matrix_rows(&mut self, m: Node) -> String {
        let saved_eqarr = std::mem::replace(&mut self.eqarr, 0);
        let saved_amp = std::mem::replace(&mut self.amp, false);
        let saved_row_amps = std::mem::replace(&mut self.row_amps, 0);
        let mut rows = vec![];
        for mr in m_children(m, "mr") {
            let cells: Vec<String> = m_children(mr, "e").map(|e| self.children(e).trim().to_string()).collect();
            rows.push(cells.join(" & "));
        }
        self.eqarr = saved_eqarr;
        self.amp = saved_amp;
        self.row_amps = saved_row_amps;
        join_tex_rows(&rows, " \\\\\n")
    }

    /// Rows of an `m:eqArr`; returns `(rows, any_amp, max_amps_in_row)`.
    fn eq_rows(&mut self, n: Node) -> (Vec<String>, bool, usize) {
        let saved_amp = std::mem::replace(&mut self.amp, false);
        let saved_row_amps = std::mem::replace(&mut self.row_amps, 0);
        self.eqarr += 1;
        let mut max_amps = 0usize;
        let mut rows = Vec::new();
        for e in m_children(n, "e") {
            self.row_amps = 0;
            rows.push(self.children(e).trim().to_string());
            max_amps = max_amps.max(self.row_amps);
        }
        self.eqarr -= 1;
        let amp = std::mem::replace(&mut self.amp, saved_amp);
        self.row_amps = saved_row_amps;
        (rows, amp, max_amps)
    }
}

fn is_content_node(n: Node) -> bool {
    if !n.is_element() || n.tag_name().name().ends_with("Pr") {
        return false;
    }
    if is_math_ns(n) || n.tag_name().name() == "AlternateContent" {
        return true;
    }
    if is_word_ns(n) {
        return matches!(
            n.tag_name().name(),
            "r" | "ins" | "moveTo" | "smartTag" | "customXml" | "sdt" | "sdtContent" | "hyperlink" | "fldSimple"
        );
    }
    false
}

/// The plain text of the `m:lim` argument of a `m:limLow`/`m:limUpp` (used to recognise braces
/// and bars that some writers, e.g. Pandoc, encode as limits).
fn lim_text(n: Node) -> String {
    match m_child(n, "lim") {
        Some(l) => l
            .descendants()
            .filter(|d| d.is_element() && d.tag_name().name() == "t")
            .filter_map(|d| d.text())
            .collect::<String>()
            .trim()
            .to_string(),
        None => String::new(),
    }
}

fn is_operator_like(e: &str) -> bool {
    let e = e.trim();
    if is_exact_cmd_group(e, "\\operatorname*") {
        return true;
    }
    matches!(
        e,
        "\\lim"
            | "\\liminf"
            | "\\limsup"
            | "\\max"
            | "\\min"
            | "\\sup"
            | "\\inf"
            | "\\det"
            | "\\Pr"
            | "\\gcd"
            | "\\sum"
            | "\\prod"
            | "\\coprod"
            | "\\bigcup"
            | "\\bigcap"
            | "\\bigvee"
            | "\\bigwedge"
            | "\\bigoplus"
            | "\\bigotimes"
            | "\\bigodot"
            | "\\biguplus"
    )
}

fn render_single_omath_display(c: &mut Conv<'_>, m: Node) -> String {
    let sig: Vec<Node> = m.children().filter(|ch| is_content_node(*ch)).collect();
    if sig.len() == 1 && is_m(sig[0], "eqArr") {
        let (rows, amp, _) = c.eq_rows(sig[0]);
        let env = if amp { "align*" } else { "gather*" };
        return format!("\\begin{{{env}}}\n{}\n\\end{{{env}}}", join_tex_rows(&rows, " \\\\\n"));
    }
    let inner = c.children(m).trim().to_string();
    if inner.is_empty() {
        return String::new();
    }
    format!("\\[\n{inner}\n\\]")
}

fn omath_para_with_conv(c: &mut Conv<'_>, node: Node) -> String {
    let maths: Vec<Node> = node.children().filter(|n| is_m(*n, "oMath")).collect();
    let has_sibling_word = node.children().any(|n| is_word_ns(n) && is_content_node(n));
    if has_sibling_word {
        let inner = c.children(node).trim().to_string();
        if inner.is_empty() {
            return String::new();
        }
        return format!("\\[\n{inner}\n\\]");
    }
    if maths.len() == 1 {
        return render_single_omath_display(c, maths[0]);
    }
    let saved_amp = std::mem::replace(&mut c.amp, false);
    let saved_row_amps = std::mem::replace(&mut c.row_amps, 0);
    c.eqarr += 1;
    let mut non_empty_idx = Vec::new();
    let mut rows = Vec::new();
    for (idx, m) in maths.iter().enumerate() {
        c.row_amps = 0;
        let s = c.children(*m).trim().to_string();
        if !s.is_empty() {
            non_empty_idx.push(idx);
            rows.push(s);
        }
    }
    c.eqarr -= 1;
    let amp = std::mem::replace(&mut c.amp, saved_amp);
    c.row_amps = saved_row_amps;
    match non_empty_idx.len() {
        0 => String::new(),
        1 => render_single_omath_display(c, maths[non_empty_idx[0]]),
        _ => {
            let env = if amp { "align*" } else { "gather*" };
            format!("\\begin{{{env}}}\n{}\n\\end{{{env}}}", join_tex_rows(&rows, " \\\\\n"))
        }
    }
}

/// Convert an `m:oMath` element to math-mode LaTeX (no surrounding `$`).
pub fn omath_to_latex(node: Node, warnings: &mut Vec<String>) -> String {
    let mut c = Conv { warnings, seen: WarnSeen::Lazy(None), eqarr: 0, fname: 0, amp: false, row_amps: 0, depth: 0 };
    c.children(node).trim().to_string()
}

pub(crate) fn omath_to_latex_seen(node: Node, warnings: &mut Vec<String>, seen: &mut HashSet<String>) -> String {
    let mut c = Conv { warnings, seen: WarnSeen::Borrowed(seen), eqarr: 0, fname: 0, amp: false, row_amps: 0, depth: 0 };
    c.children(node).trim().to_string()
}

/// Convert an `m:oMathPara` element to a display block: `\[ ... \]`, or an `align*` / `gather*`
/// environment for equation arrays and paragraphs with several equations.
pub fn omath_para_to_latex(node: Node, warnings: &mut Vec<String>) -> String {
    let mut c = Conv { warnings, seen: WarnSeen::Lazy(None), eqarr: 0, fname: 0, amp: false, row_amps: 0, depth: 0 };
    omath_para_with_conv(&mut c, node)
}

pub(crate) fn omath_para_to_latex_seen(node: Node, warnings: &mut Vec<String>, seen: &mut HashSet<String>) -> String {
    let mut c = Conv { warnings, seen: WarnSeen::Borrowed(seen), eqarr: 0, fname: 0, amp: false, row_amps: 0, depth: 0 };
    omath_para_with_conv(&mut c, node)
}

/// Parse an OMML snippet and convert it. A snippet without an `xmlns:m` declaration is wrapped in
/// `<m:oMath>` first. `m:oMathPara` roots give the display block, anything else the math content.
pub fn convert_str(xml: &str) -> anyhow::Result<String> {
    let owned;
    let src = if xml.contains("xmlns:m=") {
        xml
    } else {
        owned = format!("<m:oMath xmlns:m=\"{M_NS}\" xmlns:w=\"{W_NS}\">{xml}</m:oMath>");
        &owned
    };
    let doc = roxmltree::Document::parse_with_options(src, XML_OPTS)?;
    let root = doc.root_element();
    let mut warnings = vec![];
    if is_m(root, "oMathPara") {
        return Ok(omath_para_to_latex(root, &mut warnings));
    }
    if is_m(root, "oMath") {
        let sig: Vec<Node> = root.children().filter(|c| c.is_element()).collect();
        if sig.len() == 1 && is_m(sig[0], "oMathPara") {
            return Ok(omath_para_to_latex(sig[0], &mut warnings));
        }
        return Ok(omath_to_latex(root, &mut warnings));
    }
    let mut c = Conv { warnings: &mut warnings, seen: WarnSeen::Lazy(None), eqarr: 0, fname: 0, amp: false, row_amps: 0, depth: 0 };
    Ok(c.conv(root).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_inserts_space_after_control_words() {
        let mut s = String::from("\\alpha");
        push_tex(&mut s, "x");
        assert_eq!(s, "\\alpha x");
        let mut s = String::from("a\\\\");
        push_tex(&mut s, "x");
        assert_eq!(s, "a\\\\x");
        let mut s = String::from("\\alpha");
        push_tex(&mut s, "+");
        assert_eq!(s, "\\alpha+");
    }

    #[test]
    fn atoms() {
        assert!(is_atom("x"));
        assert!(is_atom("\\alpha"));
        assert!(is_atom("\\mathbf{x}"));
        assert!(is_atom("\\left(a+b\\right)"));
        assert!(!is_atom("ab"));
        assert!(!is_atom("\\frac{a}{b}c"));
    }

    #[test]
    fn math_alphanumerics() {
        assert_eq!(math_alnum('ℝ').unwrap(), "\\mathbb{R}");
        assert_eq!(math_alnum('\u{1D431}').unwrap(), "\\mathbf{x}");
        assert_eq!(math_alnum('\u{1D465}').unwrap(), "x");
        assert_eq!(math_alnum('\u{1D6FC}').unwrap(), "\\alpha");
    }

    #[test]
    fn unknown_element_keeps_text() {
        let out = convert_str("<m:weird><m:r><m:t>q</m:t></m:r></m:weird>").unwrap();
        assert_eq!(out, "q");
    }

    #[test]
    fn audit_omml_fixes() {
        // #15: <m:bar> defaults to \overline; explicit bot -> \underline
        assert_eq!(convert_str("<m:bar><m:e><m:r><m:t>x</m:t></m:r></m:e></m:bar>").unwrap(), "\\overline{x}");
        assert_eq!(
            convert_str("<m:bar><m:barPr><m:pos m:val=\"bot\"/></m:barPr><m:e><m:r><m:t>x</m:t></m:r></m:e></m:bar>").unwrap(),
            "\\underline{x}"
        );

        // #14: non-delimiter sepChr preserved; ⟦/⟧ handled safely
        assert_eq!(
            convert_str("<m:d><m:dPr><m:sepChr m:val=\",\"/></m:dPr><m:e><m:r><m:t>a</m:t></m:r></m:e><m:e><m:r><m:t>b</m:t></m:r></m:e></m:d>").unwrap(),
            "\\left(a, b\\right)"
        );
        assert_eq!(
            convert_str("<m:d><m:dPr><m:begChr m:val=\"⟦\"/><m:endChr m:val=\"⟧\"/></m:dPr><m:e><m:r><m:t>x</m:t></m:r></m:e></m:d>").unwrap(),
            "\\left[\\!\\left[x\\right]\\!\\right]"
        );

        // #16: cases with >2 columns uses array
        let cases3 = convert_str(
            "<m:d><m:dPr><m:begChr m:val=\"{\"/><m:endChr m:val=\"\"/></m:dPr><m:e><m:eqArr><m:e><m:r><m:t>a&amp;b&amp;c</m:t></m:r></m:e><m:e><m:r><m:t>d&amp;e&amp;f</m:t></m:r></m:e></m:eqArr></m:e></m:d>",
        )
        .unwrap();
        assert_eq!(cases3, "\\left\\{\\begin{array}{lll}\na&b&c \\\\\nd&e&f\n\\end{array}\\right.");

        // #11: oMathPara with 1 empty + 1 matrix preserves matrix '&' and escapes literal '&';
        // nested matrix inside eqArr resets eqarr so literal '&' in cell is '\&'
        let para_mat = convert_str(&format!(
            "<m:oMathPara xmlns:m=\"{M_NS}\"><m:oMath><m:d><m:e><m:m><m:mr><m:e><m:r><m:t>1</m:t></m:r></m:e><m:e><m:r><m:t>2&amp;3</m:t></m:r></m:e></m:mr></m:m></m:e></m:d></m:oMath><m:oMath/></m:oMathPara>"
        ))
        .unwrap();
        assert_eq!(para_mat, "\\[\n\\begin{pmatrix}\n1 & 2\\&3\n\\end{pmatrix}\n\\]");

        let nested = convert_str(
            "<m:eqArr><m:e><m:r><m:t>A=</m:t></m:r><m:d><m:e><m:m><m:mr><m:e><m:r><m:t>a&amp;b</m:t></m:r></m:e><m:e><m:r><m:t>c</m:t></m:r></m:e></m:mr></m:m></m:e></m:d></m:e><m:e><m:r><m:t>B=1</m:t></m:r></m:e></m:eqArr>",
        )
        .unwrap();
        assert!(nested.starts_with("\\begin{gathered}\n"), "got: {nested}");
        assert!(nested.contains("a\\&b & c"), "got: {nested}");

        // #19: sibling <w:r> in oMathPara is not dropped
        let sib = convert_str(&format!(
            "<m:oMathPara xmlns:m=\"{M_NS}\" xmlns:w=\"{W_NS}\"><m:oMath><m:eqArr><m:e><m:r><m:t>x=1</m:t></m:r></m:e></m:eqArr><w:r><w:t>(1)</w:t></w:r></m:oMath></m:oMathPara>"
        ))
        .unwrap();
        assert!(sib.contains("(1)"), "got: {sib}");

        // #12: rows starting with '[' or '*' are guarded
        let mat_br = convert_str(
            "<m:m><m:mr><m:e><m:r><m:t>a</m:t></m:r></m:e></m:mr><m:mr><m:e><m:r><m:t>[1]</m:t></m:r></m:e></m:mr><m:mr><m:e><m:r><m:t>*x</m:t></m:r></m:e></m:mr></m:m>",
        )
        .unwrap();
        assert_eq!(mat_br, "\\begin{matrix}\na \\\\\n{}[1] \\\\\n{}*x\n\\end{matrix}");

        // #13: ']' inside optional args wrapped in braces
        assert_eq!(
            convert_str("<m:rad><m:deg><m:r><m:t>[n]</m:t></m:r></m:deg><m:e><m:r><m:t>x</m:t></m:r></m:e></m:rad>").unwrap(),
            "\\sqrt[{[n]}]{x}"
        );
        assert_eq!(
            convert_str("<m:groupChr><m:groupChrPr><m:chr m:val=\"→\"/><m:pos m:val=\"top\"/></m:groupChrPr><m:e><m:r><m:t>[a]</m:t></m:r></m:e></m:groupChr>").unwrap(),
            "\\xrightarrow[{[a]}]{}"
        );

        // #17: double superscript & limit placement fixes
        assert_eq!(symbol('°'), Some("{}^{\\circ}"));
        assert!(!is_atom("'"));
        assert!(!is_atom("\\left(a\\right\\rangle\\alpha"));
        assert!(!is_atom("\\left(a\\right.x"));
        assert!(is_atom("\\left(a\\right\\rangle"));
        assert!(!is_operator_like("\\mathrm{foo}"));
        assert!(!is_operator_like("\\operatorname{sgn}"));
        assert!(!is_operator_like("\\arg"));
        assert!(is_operator_like("\\operatorname*{argmax}"));

        // #18: \mathbb / \mathcal uppercase only
        assert_eq!(
            convert_str("<m:r><m:rPr><m:scr m:val=\"double-struck\"/></m:rPr><m:t>R1a</m:t></m:r>").unwrap(),
            "\\mathbb{R}\\mathbf{1a}"
        );
        assert_eq!(
            convert_str("<m:r><m:rPr><m:scr m:val=\"script\"/></m:rPr><m:t>Lx</m:t></m:r>").unwrap(),
            "\\mathcal{L}x"
        );
        assert_eq!(math_alnum('\u{1D7D9}').unwrap(), "\\mathbf{1}");
        assert_eq!(math_alnum('\u{1D552}').unwrap(), "\\mathbf{a}");
        assert_eq!(math_alnum('\u{1D4B6}').unwrap(), "a");

        // #19: bold Greek variants & Latin-mapped capitals & nary push_tex
        assert_eq!(
            convert_str("<m:r><m:rPr><m:sty m:val=\"b\"/></m:rPr><m:t>ϕ∂∇Α</m:t></m:r>").unwrap(),
            "\\boldsymbol{\\phi}\\boldsymbol{\\partial}\\boldsymbol{\\nabla}\\mathbf{A}"
        );
        assert_eq!(
            convert_str("<m:nary><m:naryPr><m:chr m:val=\"αx\"/></m:naryPr><m:e><m:r><m:t>y</m:t></m:r></m:e></m:nary>").unwrap(),
            "\\mathop{\\alpha x} y"
        );

        // #20: DEL and C1 controls stripped
        assert_eq!(convert_str("<m:r><m:t>a\u{7F}\u{85}b</m:t></m:r>").unwrap(), "ab");

        // #3: DTD rejected
        assert!(convert_str("<!DOCTYPE foo [<!ENTITY a \"b\">]><m:oMath xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\"/>").is_err());
    }
}
