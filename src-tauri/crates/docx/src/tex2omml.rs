//! LaTeX math -> Word equations (OMML, `m:oMath`). Used by the writer.
//!
//! The converter parses a practical subset of LaTeX/amsmath math into a small tree and serialises
//! it as Office Math Markup. It never panics and always produces well-formed XML: anything it does
//! not understand is emitted as plain text and reported as a warning.
//!
//! Entry points:
//! * [`inline`] — `<m:oMath>…</m:oMath>` for inline math (`$…$`).
//! * [`display`] — `<m:oMathPara>…</m:oMathPara>` for a display equation.
//! * [`aligned`] — `<m:oMath>` holding an `m:eqArr` (one row per line, `&` as alignment points).
//! * [`split_rows`] — split a multi-line environment body on top-level `\\`.

/// Result of a conversion: the XML and plain-language warnings.
#[derive(Debug, Clone, Default)]
pub struct Omml {
    pub xml: String,
    pub warnings: Vec<String>,
}

/// Inline equation: `<m:oMath>…</m:oMath>`.
pub fn inline(tex: &str) -> Omml {
    let (body, warnings) = convert_body(tex, false);
    Omml { xml: format!("<m:oMath>{body}</m:oMath>"), warnings }
}

/// Display equation: `<m:oMathPara>` (centered) holding one `m:oMath`.
pub fn display(tex: &str) -> Omml {
    let (body, warnings) = convert_body(tex, false);
    Omml { xml: wrap_para(&format!("<m:oMath>{body}</m:oMath>")), warnings }
}

/// Several rows as an equation array (`m:eqArr`) inside one `m:oMath`. `&` become alignment points.
pub fn aligned(rows: &[String]) -> Omml {
    if rows.is_empty() {
        return Omml { xml: "<m:oMath/>".into(), warnings: Vec::new() };
    }
    let mut warnings = Vec::new();
    if rows.len() == 1 {
        let (body, w) = convert_body(&rows[0], false);
        return Omml { xml: format!("<m:oMath>{body}</m:oMath>"), warnings: w };
    }
    let mut xml = String::from("<m:oMath><m:eqArr>");
    for r in rows {
        let (body, w) = convert_body(r, true);
        warnings.extend(w);
        xml.push_str("<m:e>");
        xml.push_str(&body);
        xml.push_str("</m:e>");
    }
    xml.push_str("</m:eqArr></m:oMath>");
    dedup(&mut warnings);
    Omml { xml, warnings }
}

/// Wrap one or more `m:oMath` elements into a centered `m:oMathPara`.
pub fn wrap_para(omath: &str) -> String {
    format!("<m:oMathPara><m:oMathParaPr><m:jc m:val=\"center\"/></m:oMathParaPr>{omath}</m:oMathPara>")
}

/// The OMML children of an `m:oMath` (no wrapper) and warnings.
pub fn convert_body(tex: &str, allow_align: bool) -> (String, Vec<String>) {
    let toks = tokenize(tex);
    let mut p = Parser { src: tex, toks, i: 0, warnings: Vec::new(), depth: 0, allow_aln: allow_align };
    let nodes = p.seq(0, Font::default());
    let nodes = resolve_infix(nodes);
    let mut out = String::new();
    emit(&nodes, &mut out);
    let mut w = p.warnings;
    dedup(&mut w);
    (out, w)
}

/// Split a math body on top-level `\\` (not inside braces or nested environments). Optional
/// `*` and `[len]` spacing after `\\` are dropped. Empty trailing rows are removed.
pub fn split_rows(tex: &str) -> Vec<String> {
    let b = tex.as_bytes();
    let mut rows = Vec::new();
    let mut depth = 0i32;
    let mut env = 0i32;
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'{' => depth += 1,
            b'}' => depth = (depth - 1).max(0),
            b'\\' => {
                let word_end = |pos: usize| !b.get(pos).is_some_and(u8::is_ascii_alphabetic);
                if tex[i..].starts_with("\\begin") && word_end(i + 6) {
                    env += 1;
                    i += 6;
                    continue;
                } else if tex[i..].starts_with("\\end") && word_end(i + 4) {
                    env = (env - 1).max(0);
                    i += 4;
                    continue;
                } else if i + 1 < b.len() && b[i + 1] == b'\\' && depth <= 0 && env <= 0 {
                    rows.push(tex[start..i].to_string());
                    i += 2;
                    // optional * (nobreak)
                    let mut k = i;
                    while k < b.len() && matches!(b[k], b' ' | b'\t') {
                        k += 1;
                    }
                    if k < b.len() && b[k] == b'*' {
                        i = k + 1;
                    }
                    // optional [len]
                    let mut j = i;
                    while j < b.len() && matches!(b[j], b' ' | b'\t') {
                        j += 1;
                    }
                    if j < b.len() && b[j] == b'[' {
                        if let Some(close) = tex[j..].find(']') {
                            if looks_like_length(&tex[j + 1..j + close]) {
                                i = j + close + 1;
                            }
                        }
                    }
                    start = i;
                    continue;
                }
                i += 1; // skip escaped char
            }
            _ => {}
        }
        i += 1;
    }
    rows.push(tex[start.min(tex.len())..].to_string());
    while rows.len() > 1 && rows.last().map(|r| r.trim().is_empty()).unwrap_or(false) {
        rows.pop();
    }
    rows
}

fn looks_like_length(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty()
        && s.chars().any(|c| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ' ' || c == '\\')
}

fn dedup(v: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    v.retain(|w| seen.insert(w.clone()));
}

/// Escape text for XML element content / attribute values, dropping characters XML forbids.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\t' | '\n' | '\r' => o.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => o.push(c),
        }
    }
    o
}

// ---------------------------------------------------------------------------------------------
// Tokens

#[derive(Debug, Clone, PartialEq)]
enum T {
    Cmd(String),
    Ch(char),
    Open,
    Close,
    Sup,
    Sub,
    Amp,
    Row,
    Prime,
}

#[derive(Debug, Clone)]
struct Tok {
    t: T,
    s: usize,
    e: usize,
}

fn tokenize(src: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let end_of = |k: usize| if k < chars.len() { chars[k].0 } else { src.len() };
    let mut k = 0;
    while k < chars.len() {
        let (pos, c) = chars[k];
        match c {
            c if c.is_whitespace() => {
                k += 1;
            }
            '%' => {
                while k < chars.len() && chars[k].1 != '\n' {
                    k += 1;
                }
            }
            '\\' => {
                if k + 1 >= chars.len() {
                    out.push(Tok { t: T::Ch('\\'), s: pos, e: src.len() });
                    k += 1;
                    continue;
                }
                let n = chars[k + 1].1;
                if n.is_ascii_alphabetic() {
                    let mut j = k + 1;
                    while j < chars.len() && chars[j].1.is_ascii_alphabetic() {
                        j += 1;
                    }
                    let name = src[chars[k + 1].0..end_of(j)].to_string();
                    out.push(Tok { t: T::Cmd(name), s: pos, e: end_of(j) });
                    k = j;
                } else if n == '\\' {
                    out.push(Tok { t: T::Row, s: pos, e: end_of(k + 2) });
                    k += 2;
                } else {
                    out.push(Tok { t: T::Cmd(n.to_string()), s: pos, e: end_of(k + 2) });
                    k += 2;
                }
            }
            _ => {
                let t = match c {
                    '{' => T::Open,
                    '}' => T::Close,
                    '^' => T::Sup,
                    '_' => T::Sub,
                    '&' => T::Amp,
                    '\'' => T::Prime,
                    c => T::Ch(c),
                };
                out.push(Tok { t, s: pos, e: end_of(k + 1) });
                k += 1;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Tree

#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Font {
    /// m:sty: p (plain), b (bold), i (italic), bi (bold italic). None = default (italic letters).
    sty: Option<&'static str>,
    /// m:scr: script, double-struck, fraktur, sans-serif, monospace.
    scr: Option<&'static str>,
    /// Normal text (\text{}).
    nor: bool,
    /// Bold/italic for normal text runs (w:rPr).
    tb: bool,
    ti: bool,
}

impl Font {
    fn plain(self) -> Font {
        if self.nor {
            return self;
        }
        let sty = match self.sty {
            Some("b") | Some("bi") => Some("b"),
            _ => Some("p"),
        };
        Font { sty, ..self }
    }
}

#[derive(Debug, Clone)]
enum N {
    R(String, Font),
    Aln,
    Grp(Vec<N>),
    Scr { base: Vec<N>, sub: Option<Vec<N>>, sup: Option<Vec<N>> },
    Frac { num: Vec<N>, den: Vec<N>, ty: &'static str },
    Rad { deg: Option<Vec<N>>, e: Vec<N> },
    Nary { chr: char, und_ovr: bool, sub: Option<Vec<N>>, sup: Option<Vec<N>>, e: Vec<N> },
    Func { name: Vec<N>, e: Vec<N> },
    LimLow { e: Vec<N>, lim: Vec<N> },
    LimUpp { e: Vec<N>, lim: Vec<N> },
    D { beg: String, sep: Option<String>, end: String, es: Vec<Vec<N>> },
    M { rows: Vec<Vec<Vec<N>>>, jc: Vec<&'static str> },
    Acc { chr: char, e: Vec<N> },
    Bar { top: bool, e: Vec<N> },
    GroupChr { chr: char, top: bool, e: Vec<N> },
    EqArr(Vec<Vec<N>>),
    BorderBox(Vec<N>),
    Infix(&'static str),
}

// Stop flags for `seq`.
const S_CLOSE: u32 = 1;
const S_RIGHT: u32 = 2;
const S_END: u32 = 4;
const S_AMP: u32 = 8;
const S_ROW: u32 = 16;
const S_BRACKET: u32 = 32;
const S_REL: u32 = 64;
const S_RPAREN: u32 = 128;

const MAX_DEPTH: usize = 120;

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Tok>,
    i: usize,
    warnings: Vec<String>,
    depth: usize,
    allow_aln: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cls {
    Ord,
    Bin,
    Rel,
    UpGreek,
    Punct,
}

fn sym(name: &str) -> Option<(&'static str, Cls)> {
    use Cls::*;
    let r = match name {
        // Greek lowercase (italic)
        "alpha" => ("α", Ord),
        "beta" => ("β", Ord),
        "gamma" => ("γ", Ord),
        "delta" => ("δ", Ord),
        "epsilon" => ("ϵ", Ord),
        "varepsilon" => ("ε", Ord),
        "zeta" => ("ζ", Ord),
        "eta" => ("η", Ord),
        "theta" => ("θ", Ord),
        "vartheta" => ("ϑ", Ord),
        "iota" => ("ι", Ord),
        "kappa" => ("κ", Ord),
        "varkappa" => ("ϰ", Ord),
        "lambda" => ("λ", Ord),
        "mu" => ("μ", Ord),
        "nu" => ("ν", Ord),
        "xi" => ("ξ", Ord),
        "omicron" => ("ο", Ord),
        "pi" => ("π", Ord),
        "varpi" => ("ϖ", Ord),
        "rho" => ("ρ", Ord),
        "varrho" => ("ϱ", Ord),
        "sigma" => ("σ", Ord),
        "varsigma" => ("ς", Ord),
        "tau" => ("τ", Ord),
        "upsilon" => ("υ", Ord),
        "phi" => ("ϕ", Ord),
        "varphi" => ("φ", Ord),
        "chi" => ("χ", Ord),
        "psi" => ("ψ", Ord),
        "omega" => ("ω", Ord),
        "digamma" => ("ϝ", Ord),
        // Greek uppercase (upright)
        "Gamma" => ("Γ", UpGreek),
        "Delta" => ("Δ", UpGreek),
        "Theta" => ("Θ", UpGreek),
        "Lambda" => ("Λ", UpGreek),
        "Xi" => ("Ξ", UpGreek),
        "Pi" => ("Π", UpGreek),
        "Sigma" => ("Σ", UpGreek),
        "Upsilon" => ("Υ", UpGreek),
        "Phi" => ("Φ", UpGreek),
        "Psi" => ("Ψ", UpGreek),
        "Omega" => ("Ω", UpGreek),
        "varGamma" => ("Γ", Ord),
        "varDelta" => ("Δ", Ord),
        "varTheta" => ("Θ", Ord),
        "varLambda" => ("Λ", Ord),
        "varXi" => ("Ξ", Ord),
        "varPi" => ("Π", Ord),
        "varSigma" => ("Σ", Ord),
        "varPhi" => ("Φ", Ord),
        "varPsi" => ("Ψ", Ord),
        "varOmega" => ("Ω", Ord),
        // Ordinary symbols
        "infty" => ("∞", UpGreek),
        "partial" => ("∂", Ord),
        "nabla" => ("∇", UpGreek),
        "hbar" => ("ℏ", Ord),
        "hslash" => ("ℏ", Ord),
        "ell" => ("ℓ", Ord),
        "Re" => ("ℜ", UpGreek),
        "Im" => ("ℑ", UpGreek),
        "aleph" => ("ℵ", UpGreek),
        "beth" => ("ℶ", UpGreek),
        "wp" => ("℘", UpGreek),
        "emptyset" => ("∅", UpGreek),
        "varnothing" => ("∅", UpGreek),
        "forall" => ("∀", UpGreek),
        "exists" => ("∃", UpGreek),
        "nexists" => ("∄", UpGreek),
        "neg" | "lnot" => ("¬", UpGreek),
        "prime" => ("′", UpGreek),
        "angle" => ("∠", UpGreek),
        "measuredangle" => ("∡", UpGreek),
        "triangle" => ("△", UpGreek),
        "ldots" | "dots" | "dotsc" | "dotso" | "mathellipsis" => ("…", UpGreek),
        "cdots" | "dotsb" | "dotsm" | "dotsi" => ("⋯", UpGreek),
        "vdots" => ("⋮", UpGreek),
        "ddots" => ("⋱", UpGreek),
        "top" => ("⊤", UpGreek),
        "bot" => ("⊥", UpGreek),
        "flat" => ("♭", UpGreek),
        "natural" => ("♮", UpGreek),
        "sharp" => ("♯", UpGreek),
        "clubsuit" => ("♣", UpGreek),
        "diamondsuit" => ("♢", UpGreek),
        "heartsuit" => ("♡", UpGreek),
        "spadesuit" => ("♠", UpGreek),
        "imath" => ("ı", Ord),
        "jmath" => ("ȷ", Ord),
        "surd" => ("√", UpGreek),
        "Box" | "square" | "qed" | "qedsymbol" => ("□", UpGreek),
        "blacksquare" => ("■", UpGreek),
        "checkmark" => ("✓", UpGreek),
        "dagger" | "dag" => ("†", Bin),
        "ddagger" | "ddag" => ("‡", Bin),
        "S" => ("§", UpGreek),
        "P" => ("¶", UpGreek),
        "mho" => ("℧", UpGreek),
        "complement" => ("∁", UpGreek),
        "degree" => ("°", UpGreek),
        "backslash" => ("\\", UpGreek),
        "lbrace" => ("{", UpGreek),
        "rbrace" => ("}", UpGreek),
        "lbrack" => ("[", UpGreek),
        "rbrack" => ("]", UpGreek),
        "langle" => ("⟨", UpGreek),
        "rangle" => ("⟩", UpGreek),
        "lfloor" => ("⌊", UpGreek),
        "rfloor" => ("⌋", UpGreek),
        "lceil" => ("⌈", UpGreek),
        "rceil" => ("⌉", UpGreek),
        "lvert" | "rvert" | "vert" => ("|", UpGreek),
        "lVert" | "rVert" | "Vert" => ("‖", UpGreek),
        "star" => ("⋆", Bin),
        "bigstar" => ("★", UpGreek),
        "diamond" => ("⋄", Bin),
        "lozenge" => ("◊", UpGreek),
        "circledast" => ("⊛", Bin),
        "%" => ("%", UpGreek),
        "#" => ("#", UpGreek),
        "$" => ("$", UpGreek),
        "&" => ("&", UpGreek),
        "_" => ("_", UpGreek),
        "{" => ("{", UpGreek),
        "}" => ("}", UpGreek),
        "|" => ("‖", UpGreek),
        // Binary operators
        "pm" => ("±", Bin),
        "mp" => ("∓", Bin),
        "times" => ("×", Bin),
        "div" => ("÷", Bin),
        "cdot" => ("⋅", Bin),
        "cdotp" | "centerdot" => ("·", Bin),
        "ast" => ("∗", Bin),
        "circ" => ("∘", Bin),
        "bullet" => ("∙", Bin),
        "oplus" => ("⊕", Bin),
        "ominus" => ("⊖", Bin),
        "otimes" => ("⊗", Bin),
        "oslash" => ("⊘", Bin),
        "odot" => ("⊙", Bin),
        "cap" => ("∩", Bin),
        "cup" => ("∪", Bin),
        "sqcap" => ("⊓", Bin),
        "sqcup" => ("⊔", Bin),
        "vee" | "lor" => ("∨", Bin),
        "wedge" | "land" => ("∧", Bin),
        "setminus" | "smallsetminus" => ("∖", Bin),
        "wr" => ("≀", Bin),
        "uplus" => ("⊎", Bin),
        "amalg" => ("⨿", Bin),
        "bigtriangleup" => ("△", Bin),
        "bigtriangledown" => ("▽", Bin),
        "triangleleft" => ("◃", Bin),
        "triangleright" => ("▹", Bin),
        "lhd" => ("⊲", Bin),
        "rhd" => ("⊳", Bin),
        "unlhd" => ("⊴", Bin),
        "unrhd" => ("⊵", Bin),
        "ltimes" => ("⋉", Bin),
        "rtimes" => ("⋊", Bin),
        "boxplus" => ("⊞", Bin),
        "boxtimes" => ("⊠", Bin),
        // Relations
        "leq" | "le" => ("≤", Rel),
        "geq" | "ge" => ("≥", Rel),
        "leqslant" => ("⩽", Rel),
        "geqslant" => ("⩾", Rel),
        "neq" | "ne" => ("≠", Rel),
        "equiv" => ("≡", Rel),
        "approx" => ("≈", Rel),
        "approxeq" => ("≊", Rel),
        "sim" => ("∼", Rel),
        "simeq" => ("≃", Rel),
        "cong" => ("≅", Rel),
        "ncong" => ("≇", Rel),
        "nsim" => ("≁", Rel),
        "propto" | "varpropto" => ("∝", Rel),
        "ll" => ("≪", Rel),
        "gg" => ("≫", Rel),
        "lll" => ("⋘", Rel),
        "ggg" => ("⋙", Rel),
        "subset" => ("⊂", Rel),
        "supset" => ("⊃", Rel),
        "subseteq" => ("⊆", Rel),
        "supseteq" => ("⊇", Rel),
        "subsetneq" => ("⊊", Rel),
        "supsetneq" => ("⊋", Rel),
        "nsubseteq" => ("⊈", Rel),
        "nsupseteq" => ("⊉", Rel),
        "Subset" => ("⋐", Rel),
        "Supset" => ("⋑", Rel),
        "sqsubset" => ("⊏", Rel),
        "sqsupset" => ("⊐", Rel),
        "sqsubseteq" => ("⊑", Rel),
        "sqsupseteq" => ("⊒", Rel),
        "in" => ("∈", Rel),
        "notin" => ("∉", Rel),
        "ni" | "owns" => ("∋", Rel),
        "mid" => ("∣", Rel),
        "nmid" => ("∤", Rel),
        "parallel" => ("∥", Rel),
        "nparallel" => ("∦", Rel),
        "perp" => ("⊥", Rel),
        "models" => ("⊨", Rel),
        "vdash" => ("⊢", Rel),
        "dashv" => ("⊣", Rel),
        "vDash" => ("⊨", Rel),
        "Vdash" => ("⊩", Rel),
        "to" | "rightarrow" => ("→", Rel),
        "leftarrow" | "gets" => ("←", Rel),
        "leftrightarrow" => ("↔", Rel),
        "Rightarrow" => ("⇒", Rel),
        "Leftarrow" => ("⇐", Rel),
        "Leftrightarrow" => ("⇔", Rel),
        "implies" | "Longrightarrow" => ("⟹", Rel),
        "impliedby" | "Longleftarrow" => ("⟸", Rel),
        "iff" | "Longleftrightarrow" => ("⟺", Rel),
        "mapsto" => ("↦", Rel),
        "longmapsto" => ("⟼", Rel),
        "longrightarrow" => ("⟶", Rel),
        "longleftarrow" => ("⟵", Rel),
        "longleftrightarrow" => ("⟷", Rel),
        "uparrow" => ("↑", Rel),
        "downarrow" => ("↓", Rel),
        "updownarrow" => ("↕", Rel),
        "Uparrow" => ("⇑", Rel),
        "Downarrow" => ("⇓", Rel),
        "Updownarrow" => ("⇕", Rel),
        "nearrow" => ("↗", Rel),
        "searrow" => ("↘", Rel),
        "swarrow" => ("↙", Rel),
        "nwarrow" => ("↖", Rel),
        "hookrightarrow" => ("↪", Rel),
        "hookleftarrow" => ("↩", Rel),
        "rightharpoonup" => ("⇀", Rel),
        "rightharpoondown" => ("⇁", Rel),
        "leftharpoonup" => ("↼", Rel),
        "leftharpoondown" => ("↽", Rel),
        "rightleftharpoons" => ("⇌", Rel),
        "leftrightarrows" => ("⇆", Rel),
        "rightrightarrows" => ("⇉", Rel),
        "twoheadrightarrow" => ("↠", Rel),
        "leadsto" | "rightsquigarrow" => ("⇝", Rel),
        "doteq" => ("≐", Rel),
        "asymp" => ("≍", Rel),
        "bowtie" => ("⋈", Rel),
        "prec" => ("≺", Rel),
        "succ" => ("≻", Rel),
        "preceq" => ("⪯", Rel),
        "succeq" => ("⪰", Rel),
        "lesssim" => ("≲", Rel),
        "gtrsim" => ("≳", Rel),
        "lessgtr" => ("≶", Rel),
        "nless" => ("≮", Rel),
        "ngtr" => ("≯", Rel),
        "nleq" => ("≰", Rel),
        "ngeq" => ("≱", Rel),
        "triangleq" => ("≜", Rel),
        "coloneqq" | "coloneq" => ("≔", Rel),
        "eqqcolon" => ("≕", Rel),
        "circeq" => ("≗", Rel),
        "therefore" => ("∴", Rel),
        "because" => ("∵", Rel),
        "smile" => ("⌣", Rel),
        "frown" => ("⌢", Rel),
        "colon" => (":", Punct),
        _ => return None,
    };
    Some(r)
}

/// n-ary operators: character and whether limits go under/over by default.
fn nary(name: &str) -> Option<(char, bool)> {
    Some(match name {
        "sum" => ('∑', true),
        "prod" => ('∏', true),
        "coprod" => ('∐', true),
        "int" => ('∫', false),
        "iint" => ('∬', false),
        "iiint" => ('∭', false),
        "oint" => ('∮', false),
        "oiint" => ('∯', false),
        "bigcup" => ('⋃', true),
        "bigcap" => ('⋂', true),
        "bigvee" => ('⋁', true),
        "bigwedge" => ('⋀', true),
        "bigoplus" => ('⨁', true),
        "bigotimes" => ('⨂', true),
        "bigodot" => ('⨀', true),
        "biguplus" => ('⨄', true),
        "bigsqcup" => ('⨆', true),
        _ => return None,
    })
}

/// Function names: (display text, limits go below like \lim).
fn func(name: &str) -> Option<(&'static str, bool)> {
    Some(match name {
        "sin" => ("sin", false),
        "cos" => ("cos", false),
        "tan" => ("tan", false),
        "cot" => ("cot", false),
        "sec" => ("sec", false),
        "csc" => ("csc", false),
        "arcsin" => ("arcsin", false),
        "arccos" => ("arccos", false),
        "arctan" => ("arctan", false),
        "sinh" => ("sinh", false),
        "cosh" => ("cosh", false),
        "tanh" => ("tanh", false),
        "coth" => ("coth", false),
        "log" => ("log", false),
        "ln" => ("ln", false),
        "lg" => ("lg", false),
        "exp" => ("exp", false),
        "dim" => ("dim", false),
        "ker" => ("ker", false),
        "hom" => ("hom", false),
        "arg" => ("arg", false),
        "deg" => ("deg", false),
        "det" => ("det", true),
        "gcd" => ("gcd", true),
        "Pr" => ("Pr", true),
        "lim" => ("lim", true),
        "limsup" => ("lim sup", true),
        "liminf" => ("lim inf", true),
        "max" => ("max", true),
        "min" => ("min", true),
        "sup" => ("sup", true),
        "inf" => ("inf", true),
        "argmax" => ("arg max", true),
        "argmin" => ("arg min", true),
        _ => return None,
    })
}

fn accent(name: &str) -> Option<char> {
    Some(match name {
        "hat" | "widehat" => '\u{0302}',
        "check" | "widecheck" => '\u{030C}',
        "tilde" | "widetilde" => '\u{0303}',
        "acute" => '\u{0301}',
        "grave" => '\u{0300}',
        "dot" => '\u{0307}',
        "ddot" => '\u{0308}',
        "dddot" => '\u{20DB}',
        "breve" => '\u{0306}',
        "bar" => '\u{0305}',
        "vec" | "overrightarrow" => '\u{20D7}',
        "overleftarrow" => '\u{20D6}',
        "mathring" => '\u{030A}',
        _ => return None,
    })
}

fn delim_cmd(name: &str) -> Option<&'static str> {
    Some(match name {
        "{" | "lbrace" => "{",
        "}" | "rbrace" => "}",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "|" | "Vert" | "lVert" | "rVert" => "‖",
        "vert" | "lvert" | "rvert" | "mid" => "|",
        "lbrack" => "[",
        "rbrack" => "]",
        "uparrow" => "↑",
        "downarrow" => "↓",
        "updownarrow" => "↕",
        "Uparrow" => "⇑",
        "Downarrow" => "⇓",
        "backslash" => "\\",
        "lgroup" => "⟮",
        "rgroup" => "⟯",
        "llbracket" => "⟦",
        "rrbracket" => "⟧",
        _ => return None,
    })
}

fn negate(s: &str) -> String {
    match s {
        "∈" => "∉".into(),
        "=" => "≠".into(),
        "⊂" => "⊄".into(),
        "⊃" => "⊅".into(),
        "⊆" => "⊈".into(),
        "⊇" => "⊉".into(),
        "≤" => "≰".into(),
        "≥" => "≱".into(),
        "<" => "≮".into(),
        ">" => "≯".into(),
        "≡" => "≢".into(),
        "∼" => "≁".into(),
        "≈" => "≉".into(),
        "≅" => "≇".into(),
        "∋" => "∌".into(),
        "∣" => "∤".into(),
        "∥" => "∦".into(),
        "→" => "↛".into(),
        "⇒" => "⇏".into(),
        "⇔" => "⇎".into(),
        "∃" => "∄".into(),
        other => format!("{other}\u{0338}"),
    }
}

fn is_rel_text(s: &str) -> bool {
    matches!(s, "=" | "<" | ">" | "+" | "−" | "±" | "∓")
}

fn digit_font(font: Font) -> Font {
    let sty = if font.scr.is_some() {
        match font.sty {
            Some("b") | Some("bi") => Some("b"),
            _ => Some("p"),
        }
    } else {
        match font.sty {
            Some("b") | Some("bi") => Some("b"),
            _ => None,
        }
    };
    Font { sty, ..font }
}

fn primes_str(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => "′".into(),
        2 => "″".into(),
        3 => "‴".into(),
        4 => "⁗".into(),
        _ => "′".repeat(n),
    }
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&T> {
        self.toks.get(self.i).map(|t| &t.t)
    }

    fn warn(&mut self, w: String) {
        self.warnings.push(w);
    }

    fn warn_depth(&mut self) {
        if !self.warnings.iter().any(|w| w.contains("too deeply")) {
            self.warn("An equation is nested too deeply; part of it was kept as plain text.".into());
        }
    }

    fn is_stop(&self, t: &T, stops: u32) -> bool {
        match t {
            T::Close => stops & S_CLOSE != 0 || stops & (S_RIGHT | S_BRACKET | S_RPAREN) != 0,
            T::Amp => stops & S_AMP != 0,
            T::Row => stops & S_ROW != 0,
            T::Ch(']') => stops & S_BRACKET != 0,
            T::Ch(')') => stops & S_RPAREN != 0,
            T::Cmd(c) if c == "right" || c == "middle" => stops & S_RIGHT != 0,
            T::Cmd(c) if c == "end" => stops & S_END != 0,
            T::Ch(c) if stops & S_REL != 0 => matches!(c, '=' | '<' | '>' | '+' | '-'),
            T::Cmd(c) if stops & S_REL != 0 => {
                matches!(sym(c), Some((_, Cls::Rel)))
                    || matches!(c.as_str(), "pm" | "mp" | "quad" | "qquad")
            }
            _ => false,
        }
    }

    /// Parse a sequence until a stop token (not consumed) or end of input.
    fn seq(&mut self, stops: u32, font: Font) -> Vec<N> {
        if self.depth >= MAX_DEPTH {
            self.warn_depth();
            let Some(start_tok) = self.toks.get(self.i) else { return Vec::new() };
            let start = start_tok.s;
            let mut end = start;
            let mut bdepth = 0usize;
            while let Some(tok) = self.toks.get(self.i) {
                if bdepth == 0 && self.is_stop(&tok.t, stops) {
                    break;
                }
                match tok.t {
                    T::Open => bdepth += 1,
                    T::Close => bdepth = bdepth.saturating_sub(1),
                    _ => {}
                }
                end = tok.e;
                self.i += 1;
            }
            let raw = self.src[start..end].trim();
            return if raw.is_empty() { Vec::new() } else { vec![N::R(raw.to_string(), font.plain())] };
        }
        self.depth += 1;
        let mut out: Vec<N> = Vec::new();
        let mut paren_depth: usize = 0;
        while let Some(t) = self.peek() {
            let leading_sign = out.is_empty()
                && match t {
                    T::Ch('+' | '-') => true,
                    T::Cmd(c) if c == "pm" || c == "mp" => true,
                    _ => false,
                };
            let eff_stops = if paren_depth > 0 {
                stops & !(S_RPAREN | S_REL)
            } else if leading_sign {
                stops & !S_REL
            } else {
                stops
            };
            if self.is_stop(t, eff_stops) {
                break;
            }
            let t = t.clone();
            match t {
                T::Sup | T::Sub | T::Prime => {
                    self.i += 1;
                    let mut base = match out.last() {
                        Some(N::Aln) | Some(N::Infix(_)) | None => None,
                        Some(_) => out.pop(),
                    };
                    let (mut sub, mut sup, inner) = match base.take() {
                        Some(N::Scr { base, sub, sup }) => (sub, sup, base),
                        Some(other) => (None, None, vec![other]),
                        None => (None, None, Vec::new()),
                    };
                    match t {
                        T::Prime => {
                            let mut n = 1;
                            while self.peek() == Some(&T::Prime) {
                                self.i += 1;
                                n += 1;
                            }
                            sup.get_or_insert_with(Vec::new).push(N::R(primes_str(n), font.plain()));
                        }
                        T::Sup => {
                            let a = self.arg(font);
                            sup.get_or_insert_with(Vec::new).extend(a);
                        }
                        _ => {
                            let a = self.arg(font);
                            match sub.as_mut() {
                                Some(s) => s.extend(a),
                                None => sub = Some(a),
                            }
                        }
                    }
                    out.push(N::Scr { base: inner, sub, sup });
                }
                _ => {
                    if t == T::Ch('(') {
                        paren_depth += 1;
                    } else if t == T::Ch(')') {
                        paren_depth = paren_depth.saturating_sub(1);
                    }
                    let before = self.i;
                    let atoms = self.atom(font, stops);
                    out.extend(atoms);
                    if self.i == before {
                        // Guarantee progress.
                        self.i += 1;
                    }
                }
            }
        }
        self.depth -= 1;
        out
    }

    /// A single argument: a braced group, or one token (with its own arguments for a command).
    fn arg(&mut self, font: Font) -> Vec<N> {
        if self.depth >= MAX_DEPTH {
            self.warn_depth();
            return match self.peek() {
                Some(T::Open) => {
                    let s = self.raw_group().unwrap_or_default();
                    let s = s.trim();
                    if s.is_empty() { Vec::new() } else { vec![N::R(s.to_string(), font.plain())] }
                }
                Some(T::Close) | Some(T::Amp) | Some(T::Row) | None => Vec::new(),
                Some(_) => {
                    let tok = self.toks[self.i].clone();
                    self.i += 1;
                    vec![N::R(self.src[tok.s..tok.e].to_string(), font.plain())]
                }
            };
        }
        match self.peek() {
            None => Vec::new(),
            Some(T::Open) => {
                self.i += 1;
                let v = self.seq(S_CLOSE, font);
                if self.peek() == Some(&T::Close) {
                    self.i += 1;
                }
                resolve_infix(v)
            }
            Some(T::Ch(c)) => {
                let c = *c;
                self.i += 1;
                vec![self.char_node(c, font)]
            }
            Some(T::Close) | Some(T::Amp) | Some(T::Row) => Vec::new(),
            Some(_) => {
                let before = self.i;
                let v = self.atom(font, 0);
                if self.i == before {
                    self.i += 1;
                }
                v
            }
        }
    }

    /// Raw source text of the next braced group (for \text, \operatorname, environment names).
    fn raw_group(&mut self) -> Option<String> {
        if self.peek() != Some(&T::Open) {
            return None;
        }
        let start = self.toks[self.i].e;
        let mut depth = 0;
        let mut j = self.i;
        while j < self.toks.len() {
            match self.toks[j].t {
                T::Open => depth += 1,
                T::Close => {
                    depth -= 1;
                    if depth == 0 {
                        let end = self.toks[j].s;
                        self.i = j + 1;
                        return Some(self.src[start..end].to_string());
                    }
                }
                _ => {}
            }
            j += 1;
        }
        self.i = self.toks.len();
        Some(self.src[start.min(self.src.len())..].to_string())
    }

    /// Optional `[...]` argument, parsed as math.
    fn opt(&mut self, font: Font) -> Option<Vec<N>> {
        if self.peek() != Some(&T::Ch('[')) {
            return None;
        }
        self.i += 1;
        let v = self.seq(S_BRACKET, font);
        if self.peek() == Some(&T::Ch(']')) {
            self.i += 1;
        }
        Some(v)
    }

    /// Skip an optional `[...]` only if a matching `]` appears shortly and its trimmed content
    /// is one of `valid` (e.g. `["t", "b", "c"]`). Leaves `self.i` unchanged otherwise.
    fn skip_opt_align(&mut self, valid: &[&str]) {
        if self.peek() != Some(&T::Ch('[')) {
            return;
        }
        let open_end = self.toks[self.i].e;
        let mut j = self.i + 1;
        while j < self.toks.len() && j < self.i + 8 {
            match &self.toks[j].t {
                T::Ch(']') => {
                    let inner = self.src[open_end..self.toks[j].s].trim();
                    if valid.contains(&inner) {
                        self.i = j + 1;
                    }
                    return;
                }
                T::Open | T::Close | T::Amp | T::Row => return,
                T::Cmd(c) if c == "end" => return,
                _ => j += 1,
            }
        }
    }

    /// Skip optional `[t|b|c]` and/or `[<length>]` arguments on `multlined`.
    fn skip_opt_multlined(&mut self) {
        self.skip_opt_align(&["t", "b", "c"]);
        if self.peek() != Some(&T::Ch('[')) {
            return;
        }
        let open_end = self.toks[self.i].e;
        let mut j = self.i + 1;
        while j < self.toks.len() && j < self.i + 16 {
            match &self.toks[j].t {
                T::Ch(']') => {
                    let inner = self.src[open_end..self.toks[j].s].trim();
                    if looks_like_length(inner) {
                        self.i = j + 1;
                    }
                    return;
                }
                T::Open | T::Close | T::Amp | T::Row => return,
                T::Cmd(c) if c == "end" => return,
                _ => j += 1,
            }
        }
    }

    /// Skip an optional `[...]` only if a matching `]` is found before structural boundaries.
    fn skip_opt_bounded(&mut self) {
        if self.peek() != Some(&T::Ch('[')) {
            return;
        }
        let mut j = self.i + 1;
        let mut bdepth = 0usize;
        while j < self.toks.len() && j < self.i + 32 {
            match &self.toks[j].t {
                T::Open => bdepth += 1,
                T::Close => {
                    if bdepth == 0 {
                        return;
                    }
                    bdepth -= 1;
                }
                T::Ch(']') if bdepth == 0 => {
                    self.i = j + 1;
                    return;
                }
                T::Amp | T::Row if bdepth == 0 => return,
                T::Cmd(c) if c == "end" && bdepth == 0 => return,
                _ => {}
            }
            j += 1;
        }
    }

    fn char_node(&self, c: char, font: Font) -> N {
        if c.is_alphabetic() {
            return N::R(c.to_string(), font);
        }
        if c.is_ascii_digit() {
            return N::R(c.to_string(), digit_font(font));
        }
        let s = match c {
            '-' => "−".to_string(),
            '*' => "∗".to_string(),
            '~' => "\u{00A0}".to_string(),
            c => c.to_string(),
        };
        N::R(s, font.plain())
    }

    fn atom(&mut self, font: Font, stops: u32) -> Vec<N> {
        self.depth += 1;
        let v = self.atom_inner(font, stops);
        self.depth -= 1;
        v
    }

    fn atom_inner(&mut self, font: Font, stops: u32) -> Vec<N> {
        let Some(tok) = self.toks.get(self.i).cloned() else { return Vec::new() };
        if self.depth > MAX_DEPTH {
            // Too deeply nested: emit raw source text to guarantee termination.
            self.i += 1;
            self.warn_depth();
            return vec![N::R(self.src[tok.s..tok.e].to_string(), font.plain())];
        }
        match tok.t {
            T::Ch(c) if c.is_ascii_digit() => {
                let mut s = String::new();
                while let Some(T::Ch(d)) = self.peek() {
                    let d = *d;
                    let next_digit = matches!(self.toks.get(self.i + 1).map(|t| &t.t), Some(T::Ch(x)) if x.is_ascii_digit());
                    if d.is_ascii_digit() || (d == '.' && next_digit && !s.is_empty()) {
                        s.push(d);
                        self.i += 1;
                    } else {
                        break;
                    }
                }
                vec![N::R(s, digit_font(font))]
            }
            T::Ch(c) => {
                self.i += 1;
                vec![self.char_node(c, font)]
            }
            T::Open => {
                self.i += 1;
                let v = self.seq(S_CLOSE, font);
                if self.peek() == Some(&T::Close) {
                    self.i += 1;
                }
                vec![N::Grp(resolve_infix(v))]
            }
            T::Close => {
                self.i += 1;
                self.warn("Unbalanced braces in an equation.".into());
                Vec::new()
            }
            T::Amp => {
                self.i += 1;
                if self.allow_aln {
                    vec![N::Aln]
                } else {
                    Vec::new()
                }
            }
            T::Row => {
                self.i += 1;
                Vec::new()
            }
            T::Sup | T::Sub | T::Prime => Vec::new(), // handled by seq
            T::Cmd(name) => {
                self.i += 1;
                self.command(&name, font, stops)
            }
        }
    }

    fn command(&mut self, name: &str, font: Font, stops: u32) -> Vec<N> {
        // Symbols
        if let Some((s, cls)) = sym(name) {
            let f = match cls {
                Cls::Ord => font,
                _ => font.plain(),
            };
            return vec![N::R(s.to_string(), f)];
        }
        if let Some((chr, und_ovr)) = nary(name) {
            return vec![self.nary(chr, und_ovr, font, stops)];
        }
        if let Some((text, limits)) = func(name) {
            let n = vec![N::R(text.to_string(), Font { sty: Some("p"), ..Font::default() })];
            return self.function(n, limits, font, stops);
        }
        if let Some(chr) = accent(name) {
            let e = self.arg(font);
            return vec![N::Acc { chr, e }];
        }
        match name {
            "frac" | "dfrac" | "tfrac" => {
                let num = self.arg(font);
                let den = self.arg(font);
                vec![N::Frac { num, den, ty: "bar" }]
            }
            "cfrac" => {
                self.skip_opt_align(&["l", "r", "c"]);
                let num = self.arg(font);
                let den = self.arg(font);
                vec![N::Frac { num, den, ty: "bar" }]
            }
            "nicefrac" | "sfrac" => {
                let num = self.arg(font);
                let den = self.arg(font);
                vec![N::Frac { num, den, ty: "skw" }]
            }
            "binom" | "dbinom" | "tbinom" => {
                let num = self.arg(font);
                let den = self.arg(font);
                vec![binom(num, den)]
            }
            "over" => vec![N::Infix("over")],
            "choose" => vec![N::Infix("choose")],
            "atop" => vec![N::Infix("atop")],
            "sqrt" => {
                let deg = self.opt(font);
                let e = self.arg(font);
                vec![N::Rad { deg, e }]
            }
            "left" => vec![self.left_right(font)],
            "right" | "middle" => {
                // stray \right: drop it and its delimiter
                self.delim();
                Vec::new()
            }
            "big" | "Big" | "bigg" | "Bigg" | "bigl" | "Bigl" | "biggl" | "Biggl" | "bigr" | "Bigr" | "biggr"
            | "Biggr" | "bigm" | "Bigm" | "biggm" | "Biggm" => {
                let d = self.delim();
                if d.is_empty() {
                    Vec::new()
                } else {
                    vec![N::R(d, font.plain())]
                }
            }
            "overline" => {
                let e = self.arg(font);
                vec![N::Bar { top: true, e }]
            }
            "underline" => {
                let e = self.arg(font);
                vec![N::Bar { top: false, e }]
            }
            "overbrace" | "underbrace" | "overbracket" | "underbracket" => {
                let top = name.starts_with("over");
                let chr = match name {
                    "overbrace" => '⏞',
                    "underbrace" => '⏟',
                    "overbracket" => '⎴',
                    _ => '⎵',
                };
                let e = self.arg(font);
                let g = N::GroupChr { chr, top, e };
                // label via ^ (over) or _ (under)
                let want = if top { T::Sup } else { T::Sub };
                if self.peek() == Some(&want) {
                    self.i += 1;
                    let lim = self.arg(font);
                    if top {
                        vec![N::LimUpp { e: vec![g], lim }]
                    } else {
                        vec![N::LimLow { e: vec![g], lim }]
                    }
                } else {
                    vec![g]
                }
            }
            "overset" | "stackrel" => {
                let lim = self.arg(font);
                let e = self.arg(font);
                vec![N::LimUpp { e, lim }]
            }
            "underset" => {
                let lim = self.arg(font);
                let e = self.arg(font);
                vec![N::LimLow { e, lim }]
            }
            "xrightarrow" | "xleftarrow" | "xLeftarrow" | "xRightarrow" | "xleftrightarrow" | "xmapsto" => {
                let below = self.opt(font);
                let above = self.arg(font);
                let arrow = match name {
                    "xrightarrow" => "→",
                    "xleftarrow" => "←",
                    "xLeftarrow" => "⇐",
                    "xRightarrow" => "⇒",
                    "xleftrightarrow" => "↔",
                    _ => "↦",
                };
                let mut e = vec![N::R(arrow.into(), font.plain())];
                if let Some(b) = below {
                    e = vec![N::LimLow { e, lim: b }];
                }
                vec![N::LimUpp { e, lim: above }]
            }
            "boxed" | "fbox" => {
                let e = self.arg(font);
                vec![N::BorderBox(e)]
            }
            "text" | "textrm" | "textnormal" | "mbox" | "hbox" | "textup" | "textmd" | "textsf" | "texttt" | "textbf"
            | "textit" | "emph" | "textsl" | "intertext" | "shortintertext" => {
                let raw = self.raw_group().unwrap_or_default();
                let f = Font {
                    nor: true,
                    tb: name == "textbf" || font.tb,
                    ti: matches!(name, "textit" | "emph" | "textsl") || font.ti,
                    ..Font::default()
                };
                text_nodes(&raw, f, self)
            }
            "mathrm" | "rm" | "mathup" => self.styled(name, Font { sty: Some("p"), scr: None, ..font }),
            "mathnormal" => self.styled(name, Font { sty: None, scr: None, ..font }),
            "mathbf" | "bf" => self.styled(name, Font { sty: Some("b"), scr: None, ..font }),
            "boldsymbol" | "bm" | "pmb" => self.styled(name, Font { sty: Some("bi"), ..font }),
            "mathit" | "it" => self.styled(name, Font { sty: Some("i"), scr: None, ..font }),
            "mathcal" | "cal" | "mathscr" => self.styled(name, Font { sty: Some("p"), scr: Some("script"), ..font }),
            "mathbb" | "Bbb" => self.styled(name, Font { sty: Some("p"), scr: Some("double-struck"), ..font }),
            "mathfrak" | "frak" => self.styled(name, Font { sty: Some("p"), scr: Some("fraktur"), ..font }),
            "mathsf" | "sf" => self.styled(name, Font { sty: Some("p"), scr: Some("sans-serif"), ..font }),
            "mathtt" | "tt" => self.styled(name, Font { sty: Some("p"), scr: Some("monospace"), ..font }),
            "operatorname" | "operatornamewithlimits" => {
                let star = if self.peek() == Some(&T::Ch('*')) {
                    self.i += 1;
                    true
                } else {
                    name == "operatornamewithlimits"
                };
                let f = Font { sty: Some("p"), ..Font::default() };
                let n = self.arg(f);
                self.function(n, star, font, stops)
            }
            "mathop" => {
                let n = self.arg(font.plain());
                self.function(n, true, font, stops)
            }
            "mathrel" | "mathbin" | "mathord" | "mathpunct" | "mathinner" | "ensuremath" | "displaystyle" | "textstyle"
            | "scriptstyle" | "scriptscriptstyle" | "mathstrut" | "strut" | "limits" | "nolimits" | "nonumber"
            | "notag" | "allowbreak" | "nobreak" | "relax" | "protect" | "smash" | "cancel" | "bcancel" | "xcancel"
            | "cancelto" | "color" | "textcolor" | "colorbox" | "hphantom" | "vphantom" | "phantom" | "label" | "tag"
            | "hspace" | "vspace" | "mspace" | "kern" | "mkern" | "hskip" | "rule" => self.misc(name, font),
            "not" => {
                let mut next = self.arg(font);
                if let Some(N::R(s, _)) = next.first_mut() {
                    *s = negate(s);
                    next
                } else {
                    next.push(N::R("\u{0338}".into(), font.plain()));
                    next
                }
            }
            "pmod" => {
                let e = self.arg(font);
                let mut inner = vec![N::R("mod\u{00A0}".into(), Font { sty: Some("p"), ..Font::default() })];
                inner.extend(e);
                vec![N::R("\u{2004}".into(), font.plain()), N::D { beg: "(".into(), sep: None, end: ")".into(), es: vec![inner] }]
            }
            "bmod" | "mod" => vec![N::R("\u{2005}mod\u{2005}".into(), Font { sty: Some("p"), ..Font::default() })],
            "pod" => {
                let e = self.arg(font);
                vec![N::D { beg: "(".into(), sep: None, end: ")".into(), es: vec![e] }]
            }
            "substack" => {
                // rows separated by \\ inside a group
                if self.peek() == Some(&T::Open) {
                    self.i += 1;
                    let mut rows = Vec::new();
                    loop {
                        let r = self.seq(S_CLOSE | S_ROW, font);
                        rows.push(r);
                        match self.peek() {
                            Some(T::Row) => self.i += 1,
                            Some(T::Close) => {
                                self.i += 1;
                                break;
                            }
                            _ => break,
                        }
                    }
                    vec![N::EqArr(rows)]
                } else {
                    self.arg(font)
                }
            }
            "begin" => self.environment(font),
            "end" => {
                // stray \end{..}
                self.raw_group();
                Vec::new()
            }
            "," | "thinspace" => vec![N::R("\u{2009}".into(), font.plain())],
            ":" | ">" | "medspace" => vec![N::R("\u{205F}".into(), font.plain())],
            ";" | "thickspace" => vec![N::R("\u{2004}".into(), font.plain())],
            "!" | "negthinspace" | "negmedspace" | "negthickspace" | "/" | "@" | "-" => Vec::new(),
            " " | "nobreakspace" | "space" => vec![N::R("\u{00A0}".into(), font.plain())],
            "quad" => vec![N::R("\u{2003}".into(), font.plain())],
            "qquad" => vec![N::R("\u{2003}\u{2003}".into(), font.plain())],
            "enspace" => vec![N::R("\u{2002}".into(), font.plain())],
            "\\" => Vec::new(),
            "lbrace" | "rbrace" => vec![N::R(delim_cmd(name).unwrap_or("").into(), font.plain())],
            "ldotp" => vec![N::R(".".into(), font.plain())],
            "hline" | "cline" | "toprule" | "midrule" | "bottomrule" | "hdashline" => {
                if name == "cline" {
                    self.raw_group();
                }
                Vec::new()
            }
            _ => {
                if let Some(d) = delim_cmd(name) {
                    return vec![N::R(d.into(), font.plain())];
                }
                self.warn(format!("Unknown math command \\{name} was kept as text."));
                vec![N::R(name.to_string(), font.plain())]
            }
        }
    }

    fn misc(&mut self, name: &str, font: Font) -> Vec<N> {
        match name {
            "mathrel" | "mathbin" | "mathord" | "mathpunct" | "mathinner" | "ensuremath" | "cancel" | "bcancel"
            | "xcancel" => self.arg(font),
            "smash" => {
                self.skip_opt_align(&["t", "b"]);
                self.arg(font)
            }
            "cancelto" => {
                self.raw_group();
                self.arg(font)
            }
            "color" => {
                self.skip_opt_bounded();
                self.raw_group();
                Vec::new()
            }
            "textcolor" | "colorbox" => {
                self.skip_opt_bounded();
                self.raw_group();
                self.arg(font)
            }
            "hphantom" | "vphantom" | "phantom" => {
                self.arg(font);
                Vec::new()
            }
            "label" | "tag" => {
                if self.peek() == Some(&T::Ch('*')) {
                    self.i += 1;
                }
                self.raw_group();
                Vec::new()
            }
            "hspace" | "vspace" | "mspace" => {
                if self.peek() == Some(&T::Ch('*')) {
                    self.i += 1;
                }
                self.raw_group();
                if name == "vspace" {
                    Vec::new()
                } else {
                    vec![N::R("\u{2003}".into(), font.plain())]
                }
            }
            "kern" | "mkern" | "hskip" => {
                // \kern 3pt : consume optional sign, number, and 2-letter TeX unit without eating following variables.
                while matches!(self.peek(), Some(T::Ch('+' | '-'))) {
                    self.i += 1;
                }
                while matches!(self.peek(), Some(T::Ch(c)) if c.is_ascii_digit() || *c == '.') {
                    self.i += 1;
                }
                if let (Some(T::Ch(a)), Some(T::Ch(b))) = (self.toks.get(self.i).map(|t| &t.t), self.toks.get(self.i + 1).map(|t| &t.t)) {
                    let unit = [a.to_ascii_lowercase(), b.to_ascii_lowercase()];
                    if matches!(
                        unit,
                        ['p', 't'] | ['e', 'm'] | ['e', 'x'] | ['m', 'u'] | ['c', 'm'] | ['m', 'm']
                            | ['i', 'n'] | ['b', 'p'] | ['p', 'c'] | ['s', 'p'] | ['d', 'd'] | ['c', 'c']
                    ) {
                        self.i += 2;
                    }
                }
                Vec::new()
            }
            "rule" => {
                self.skip_opt_bounded();
                self.raw_group();
                self.raw_group();
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn styled(&mut self, _name: &str, f: Font) -> Vec<N> {
        // \mathbf{x} takes an argument; old-style \bf switches the rest of the group.
        if self.peek() == Some(&T::Open) || !matches!(_name, "rm" | "bf" | "it" | "cal" | "sf" | "tt") {
            return self.arg(f);
        }
        let v = self.seq(S_CLOSE | S_RIGHT | S_END | S_AMP | S_ROW, f);
        vec![N::Grp(v)]
    }

    /// Read a delimiter after \left, \right, \big...: returns its text ("" for `.`).
    fn delim(&mut self) -> String {
        match self.peek().cloned() {
            Some(T::Ch(c)) => {
                self.i += 1;
                if c == '.' {
                    String::new()
                } else {
                    c.to_string()
                }
            }
            Some(T::Cmd(c)) => {
                self.i += 1;
                delim_cmd(&c).map(|s| s.to_string()).unwrap_or_default()
            }
            Some(T::Open) => {
                // \left{ is invalid but appears; treat literally
                self.i += 1;
                "{".into()
            }
            _ => String::new(),
        }
    }

    fn left_right(&mut self, font: Font) -> N {
        let beg = self.delim();
        let mut es = Vec::new();
        let mut sep = None;
        let mut end = String::new();
        loop {
            let e = self.seq(S_RIGHT, font);
            es.push(resolve_infix(e));
            match self.peek().cloned() {
                Some(T::Cmd(c)) if c == "middle" => {
                    self.i += 1;
                    let d = self.delim();
                    if sep.is_none() {
                        sep = Some(d);
                    }
                }
                Some(T::Cmd(c)) if c == "right" => {
                    self.i += 1;
                    end = self.delim();
                    break;
                }
                Some(T::Close) => {
                    // missing \right before the end of a group
                    self.warn("A \\left delimiter has no matching \\right.".into());
                    break;
                }
                _ => break,
            }
        }
        N::D { beg, sep, end, es }
    }

    fn nary(&mut self, chr: char, mut und_ovr: bool, font: Font, stops: u32) -> N {
        let mut sub = None;
        let mut sup = None;
        loop {
            match self.peek() {
                Some(T::Cmd(c)) if c == "limits" => {
                    self.i += 1;
                    und_ovr = true;
                }
                Some(T::Cmd(c)) if c == "nolimits" => {
                    self.i += 1;
                    und_ovr = false;
                }
                Some(T::Cmd(c)) if c == "displaystyle" => self.i += 1,
                Some(T::Sub) => {
                    self.i += 1;
                    sub = Some(self.arg(font));
                }
                Some(T::Sup) => {
                    self.i += 1;
                    sup = Some(self.arg(font));
                }
                _ => break,
            }
        }
        let body_stops = (stops & (S_CLOSE | S_RIGHT | S_END | S_AMP | S_ROW | S_BRACKET | S_RPAREN)) | S_REL;
        let e = resolve_infix(self.seq(body_stops, font));
        N::Nary { chr, und_ovr, sub, sup, e }
    }

    fn function(&mut self, name: Vec<N>, mut limits: bool, font: Font, stops: u32) -> Vec<N> {
        let mut fname = name;
        // scripts on the function name
        let mut sub = None;
        let mut sup = None;
        loop {
            match self.peek() {
                Some(T::Sub) => {
                    self.i += 1;
                    sub = Some(self.arg(font));
                }
                Some(T::Sup) => {
                    self.i += 1;
                    sup = Some(self.arg(font));
                }
                Some(T::Cmd(c)) if c == "limits" => {
                    self.i += 1;
                    limits = true;
                }
                Some(T::Cmd(c)) if c == "nolimits" => {
                    self.i += 1;
                    limits = false;
                }
                _ => break,
            }
        }
        if limits {
            if let Some(lim) = sub.take() {
                fname = vec![N::LimLow { e: fname, lim }];
            }
            if let Some(lim) = sup.take() {
                fname = vec![N::LimUpp { e: fname, lim }];
            }
        } else if sub.is_some() || sup.is_some() {
            fname = vec![N::Scr { base: fname, sub, sup }];
        }
        // argument
        let e = match self.peek() {
            None => None,
            Some(t) if self.is_stop(t, stops | S_REL) => None,
            Some(T::Close) | Some(T::Amp) | Some(T::Row) | Some(T::Sup) | Some(T::Sub) => None,
            Some(T::Ch(',' | ';' | '.' | ')' | ']' | '|' | '!' | ':' | '?')) => None,
            Some(T::Ch('(')) => {
                self.i += 1;
                let inner = resolve_infix(self.seq(S_RPAREN, font));
                let end = if self.peek() == Some(&T::Ch(')')) {
                    self.i += 1;
                    ")"
                } else {
                    ""
                };
                Some(vec![N::D { beg: "(".into(), sep: None, end: end.into(), es: vec![inner] }])
            }
            Some(T::Cmd(c)) if matches!(sym(c), Some((_, Cls::Rel)) | Some((_, Cls::Bin))) || c == "quad" || c == "qquad" || c == "," || c == ";" || c == "right" || c == "end" => None,
            Some(_) => Some(self.atom_with_scripts(font)),
        };
        match e {
            Some(e) => vec![N::Func { name: fname, e }],
            None => fname,
        }
    }

    fn atom_with_scripts(&mut self, font: Font) -> Vec<N> {
        let before = self.i;
        let mut v = self.atom(font, 0);
        if self.i == before {
            self.i += 1;
        }
        while let Some(T::Sub | T::Sup | T::Prime) = self.peek() {
            let t = self.peek().cloned();
            self.i += 1;
            let (inner, mut sub, mut sup) = match v.pop() {
                Some(N::Scr { base, sub, sup }) => (base, sub, sup),
                Some(o) => (vec![o], None, None),
                None => (Vec::new(), None, None),
            };
            match t {
                Some(T::Sub) => {
                    let a = self.arg(font);
                    match sub.as_mut() {
                        Some(s) => s.extend(a),
                        None => sub = Some(a),
                    }
                }
                Some(T::Sup) => {
                    let a = self.arg(font);
                    sup.get_or_insert_with(Vec::new).extend(a);
                }
                _ => {
                    let mut n = 1usize;
                    while self.peek() == Some(&T::Prime) {
                        self.i += 1;
                        n += 1;
                    }
                    sup.get_or_insert_with(Vec::new).push(N::R(primes_str(n), font.plain()));
                }
            }
            v.push(N::Scr { base: inner, sub, sup });
        }
        v
    }

    fn environment(&mut self, font: Font) -> Vec<N> {
        let name = self.raw_group().unwrap_or_default();
        let name = name.trim().to_string();
        let base = name.trim_end_matches('*');
        let (beg, end): (&str, &str) = match base {
            "pmatrix" | "psmallmatrix" => ("(", ")"),
            "bmatrix" | "bsmallmatrix" => ("[", "]"),
            "Bmatrix" | "Bsmallmatrix" => ("{", "}"),
            "vmatrix" | "vsmallmatrix" => ("|", "|"),
            "Vmatrix" | "Vsmallmatrix" => ("‖", "‖"),
            "cases" | "dcases" | "cases*" => ("{", ""),
            "rcases" | "drcases" => ("", "}"),
            _ => ("", ""),
        };
        match base {
            "matrix" | "smallmatrix" | "pmatrix" | "bmatrix" | "Bmatrix" | "vmatrix" | "Vmatrix" | "psmallmatrix"
            | "bsmallmatrix" | "Bsmallmatrix" | "vsmallmatrix" | "Vsmallmatrix" | "array" | "cases" | "dcases"
            | "rcases" | "drcases" | "subarray" => {
                let mut jc: Vec<&'static str> = Vec::new();
                if base == "array" || base == "subarray" {
                    if base == "array" {
                        self.skip_opt_align(&["t", "b", "c"]);
                    }
                    let spec = self.raw_group().unwrap_or_default();
                    jc = col_spec(&spec);
                }
                if base.contains("cases") {
                    jc = vec!["left", "left"];
                }
                if name.ends_with('*') && base.ends_with("matrix") {
                    self.skip_opt_align(&["l", "c", "r"]);
                }
                let rows = self.grid(font, true);
                let m = N::M { rows, jc };
                if beg.is_empty() && end.is_empty() {
                    vec![m]
                } else {
                    vec![N::D { beg: beg.into(), sep: None, end: end.into(), es: vec![vec![m]] }]
                }
            }
            "aligned" | "split" | "gathered" | "alignedat" | "alignat" | "align" | "eqnarray" | "gather"
            | "multline" | "multlined" | "equation" | "flalign" | "lgathered" | "rgathered" => {
                if base == "alignedat" || base == "alignat" {
                    self.raw_group();
                }
                if base == "aligned" || base == "gathered" {
                    self.skip_opt_align(&["t", "b", "c"]);
                } else if base == "multlined" {
                    self.skip_opt_multlined();
                }
                let saved = self.allow_aln;
                self.allow_aln = !base.contains("gather") && !base.contains("multline") && base != "equation";
                let rows = self.grid(font, false);
                self.allow_aln = saved;
                let rows: Vec<Vec<N>> = rows.into_iter().map(|r| r.into_iter().flatten().collect()).collect();
                if rows.len() == 1 {
                    rows.into_iter().flatten().collect()
                } else {
                    vec![N::EqArr(rows)]
                }
            }
            _ => {
                self.warn(format!("Unknown math environment \"{name}\" was converted as a matrix."));
                let rows = self.grid(font, true);
                vec![N::M { rows, jc: Vec::new() }]
            }
        }
    }

    /// Parse rows/cells until \end{...}. With `cells` = false, `&` stays in the row as Aln.
    fn grid(&mut self, font: Font, cells: bool) -> Vec<Vec<Vec<N>>> {
        let mut rows: Vec<Vec<Vec<N>>> = Vec::new();
        let mut row: Vec<Vec<N>> = Vec::new();
        let stops = S_END | S_ROW | if cells { S_AMP } else { 0 };
        loop {
            let cell = resolve_infix(self.seq(stops, font));
            row.push(cell);
            match self.peek().cloned() {
                Some(T::Amp) => {
                    self.i += 1;
                }
                Some(T::Row) => {
                    self.i += 1;
                    if self.peek() == Some(&T::Ch('*')) {
                        self.i += 1;
                    }
                    // optional [len]
                    if self.peek() == Some(&T::Ch('[')) {
                        let save = self.i;
                        let mut j = self.i + 1;
                        let mut ok = false;
                        while j < self.toks.len() && j < self.i + 12 {
                            if self.toks[j].t == T::Ch(']') {
                                ok = looks_like_length(&self.src[self.toks[self.i].e..self.toks[j].s]);
                                break;
                            }
                            j += 1;
                        }
                        if ok {
                            self.i = j + 1;
                        } else {
                            self.i = save;
                        }
                    }
                    rows.push(std::mem::take(&mut row));
                }
                Some(T::Cmd(c)) if c == "end" => {
                    self.i += 1;
                    self.raw_group();
                    break;
                }
                _ => break,
            }
        }
        rows.push(row);
        // drop trailing empty row
        if rows.len() > 1 && rows.last().map(|r| r.iter().all(|c| c.is_empty())).unwrap_or(false) {
            rows.pop();
        }
        rows
    }
}

fn binom(num: Vec<N>, den: Vec<N>) -> N {
    N::D {
        beg: "(".into(),
        sep: None,
        end: ")".into(),
        es: vec![vec![N::Frac { num, den, ty: "noBar" }]],
    }
}

fn col_spec(spec: &str) -> Vec<&'static str> {
    let mut v = Vec::new();
    let mut depth = 0i32;
    for c in spec.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth = (depth - 1).max(0),
            'l' if depth == 0 => v.push("left"),
            'c' if depth == 0 => v.push("center"),
            'r' if depth == 0 => v.push("right"),
            _ => {}
        }
    }
    v
}

const MAX_INFIX_DEPTH: usize = 32;
const MAX_EMIT_DEPTH: usize = 200;

fn resolve_infix(v: Vec<N>) -> Vec<N> {
    if !v.iter().any(|n| matches!(n, N::Infix(_))) {
        return v;
    }
    // Single-pass O(N) iterative split; cap nesting depth to prevent deep trees / stack overflow.
    let mut segs: Vec<Vec<N>> = Vec::new();
    let mut ops: Vec<&'static str> = Vec::new();
    let mut cur = Vec::new();
    for n in v {
        if let N::Infix(kind) = n {
            if ops.len() < MAX_INFIX_DEPTH {
                segs.push(std::mem::take(&mut cur));
                ops.push(kind);
            }
        } else {
            cur.push(n);
        }
    }
    segs.push(cur);
    // Right-associative iterative fold.
    let mut den = segs.pop().unwrap_or_default();
    while let (Some(kind), Some(num)) = (ops.pop(), segs.pop()) {
        let node = match kind {
            "choose" => binom(num, den),
            "atop" => N::Frac { num, den, ty: "noBar" },
            _ => N::Frac { num, den, ty: "bar" },
        };
        den = vec![node];
    }
    den
}

/// Text inside \text{...}: unescape a few things; nested $...$ math is converted recursively.
fn text_nodes(raw: &str, f: Font, p: &mut Parser) -> Vec<N> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let flush_buf = |buf: &mut String, out: &mut Vec<N>| {
        if !buf.is_empty() {
            let s = std::mem::take(buf).replace("---", "—").replace("--", "–");
            out.push(N::R(s, f));
        }
    };
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.peek().copied() {
                Some(n) if !n.is_ascii_alphabetic() => {
                    chars.next();
                    match n {
                        ' ' | ',' | ';' | ':' => buf.push(' '),
                        '\\' => buf.push(' '),
                        _ => buf.push(n),
                    }
                }
                Some(_) => {
                    let mut name = String::new();
                    while let Some(&n) = chars.peek() {
                        if n.is_ascii_alphabetic() {
                            name.push(n);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    match name.as_str() {
                        "quad" => buf.push('\u{2003}'),
                        "qquad" => buf.push_str("\u{2003}\u{2003}"),
                        "ldots" | "dots" => buf.push('…'),
                        "textbf" | "textit" | "emph" | "text" | "textrm" | "mbox" => {}
                        _ => {}
                    }
                }
                None => {}
            },
            '{' | '}' => {}
            '~' => buf.push('\u{00A0}'),
            '$' => {
                flush_buf(&mut buf, &mut out);
                let mut inner = String::new();
                let mut bdepth = 0usize;
                while let Some(n) = chars.next() {
                    match n {
                        '\\' => {
                            inner.push('\\');
                            if let Some(esc_c) = chars.next() {
                                inner.push(esc_c);
                            }
                        }
                        '{' => {
                            bdepth += 1;
                            inner.push('{');
                        }
                        '}' => {
                            bdepth = bdepth.saturating_sub(1);
                            inner.push('}');
                        }
                        '$' if bdepth == 0 => break,
                        _ => inner.push(n),
                    }
                }
                if p.depth >= MAX_DEPTH {
                    p.warn_depth();
                    if !inner.is_empty() {
                        out.push(N::R(inner, f));
                    }
                } else {
                    let toks = tokenize(&inner);
                    let mut sub = Parser { src: &inner, toks, i: 0, warnings: Vec::new(), depth: p.depth + 1, allow_aln: false };
                    let nodes = resolve_infix(sub.seq(0, Font::default()));
                    p.warnings.extend(sub.warnings);
                    out.push(N::Grp(nodes));
                }
            }
            c if c.is_whitespace() => {
                if !buf.ends_with(' ') {
                    buf.push(' ');
                }
            }
            c => buf.push(c),
        }
    }
    flush_buf(&mut buf, &mut out);
    out
}

// ---------------------------------------------------------------------------------------------
// Emission

fn run(o: &mut String, text: &str, f: &Font, aln: bool) {
    o.push_str("<m:r>");
    let has_mpr = f.nor || f.sty.is_some() || f.scr.is_some() || aln;
    if has_mpr {
        o.push_str("<m:rPr>");
        if f.nor {
            o.push_str("<m:nor/>");
        } else {
            if let Some(s) = f.scr {
                o.push_str(&format!("<m:scr m:val=\"{s}\"/>"));
            }
            if let Some(s) = f.sty {
                o.push_str(&format!("<m:sty m:val=\"{s}\"/>"));
            }
        }
        if aln {
            o.push_str("<m:aln/>");
        }
        o.push_str("</m:rPr>");
    }
    if f.nor && (f.tb || f.ti) {
        o.push_str("<w:rPr>");
        if f.tb {
            o.push_str("<w:b/>");
        }
        if f.ti {
            o.push_str("<w:i/>");
        }
        o.push_str("</w:rPr>");
    }
    o.push_str("<m:t xml:space=\"preserve\">");
    o.push_str(&esc(text));
    o.push_str("</m:t></m:r>");
}

fn wrap(o: &mut String, tag: &str, nodes: &[N], depth: usize) {
    if nodes.is_empty() || depth > MAX_EMIT_DEPTH {
        o.push_str(&format!("<m:{tag}/>"));
    } else {
        o.push_str(&format!("<m:{tag}>"));
        emit_depth(nodes, o, depth);
        o.push_str(&format!("</m:{tag}>"));
    }
}

fn attr(s: &str) -> String {
    esc(s)
}

fn emit(nodes: &[N], o: &mut String) {
    emit_depth(nodes, o, 0);
}

fn emit_depth(nodes: &[N], o: &mut String, depth: usize) {
    if depth > MAX_EMIT_DEPTH {
        return;
    }
    let mut i = 0;
    let mut aln = false;
    while i < nodes.len() {
        if aln && !matches!(nodes[i], N::R(..)) {
            run(o, "\u{200B}", &Font::default(), true);
            aln = false;
        }
        match &nodes[i] {
            N::R(t, f) => {
                let mut text = t.clone();
                let mut j = i + 1;
                while let Some(N::R(t2, f2)) = nodes.get(j) {
                    if f2 == f && !is_rel_text(t2) && !is_rel_text(&text) {
                        text.push_str(t2);
                        j += 1;
                    } else {
                        break;
                    }
                }
                run(o, &text, f, aln);
                aln = false;
                i = j;
                continue;
            }
            N::Aln => aln = true,
            N::Grp(v) => emit_depth(v, o, depth + 1),
            N::Infix(_) => {}
            N::Scr { base, sub, sup } => match (sub, sup) {
                (Some(s), Some(p)) => {
                    o.push_str("<m:sSubSup>");
                    wrap(o, "e", base, depth + 1);
                    wrap(o, "sub", s, depth + 1);
                    wrap(o, "sup", p, depth + 1);
                    o.push_str("</m:sSubSup>");
                }
                (Some(s), None) => {
                    o.push_str("<m:sSub>");
                    wrap(o, "e", base, depth + 1);
                    wrap(o, "sub", s, depth + 1);
                    o.push_str("</m:sSub>");
                }
                (None, Some(p)) => {
                    o.push_str("<m:sSup>");
                    wrap(o, "e", base, depth + 1);
                    wrap(o, "sup", p, depth + 1);
                    o.push_str("</m:sSup>");
                }
                (None, None) => emit_depth(base, o, depth + 1),
            },
            N::Frac { num, den, ty } => {
                o.push_str(&format!("<m:f><m:fPr><m:type m:val=\"{ty}\"/></m:fPr>"));
                wrap(o, "num", num, depth + 1);
                wrap(o, "den", den, depth + 1);
                o.push_str("</m:f>");
            }
            N::Rad { deg, e } => {
                o.push_str("<m:rad>");
                match deg {
                    Some(d) if !d.is_empty() => {
                        o.push_str("<m:radPr><m:degHide m:val=\"0\"/></m:radPr>");
                        wrap(o, "deg", d, depth + 1);
                    }
                    _ => o.push_str("<m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/>"),
                }
                wrap(o, "e", e, depth + 1);
                o.push_str("</m:rad>");
            }
            N::Nary { chr, und_ovr, sub, sup, e } => {
                o.push_str("<m:nary><m:naryPr>");
                o.push_str(&format!("<m:chr m:val=\"{chr}\"/>"));
                o.push_str(&format!("<m:limLoc m:val=\"{}\"/>", if *und_ovr { "undOvr" } else { "subSup" }));
                if sub.is_none() {
                    o.push_str("<m:subHide m:val=\"1\"/>");
                }
                if sup.is_none() {
                    o.push_str("<m:supHide m:val=\"1\"/>");
                }
                o.push_str("</m:naryPr>");
                wrap(o, "sub", sub.as_deref().unwrap_or(&[]), depth + 1);
                wrap(o, "sup", sup.as_deref().unwrap_or(&[]), depth + 1);
                wrap(o, "e", e, depth + 1);
                o.push_str("</m:nary>");
            }
            N::Func { name, e } => {
                o.push_str("<m:func>");
                wrap(o, "fName", name, depth + 1);
                wrap(o, "e", e, depth + 1);
                o.push_str("</m:func>");
            }
            N::LimLow { e, lim } => {
                o.push_str("<m:limLow>");
                wrap(o, "e", e, depth + 1);
                wrap(o, "lim", lim, depth + 1);
                o.push_str("</m:limLow>");
            }
            N::LimUpp { e, lim } => {
                o.push_str("<m:limUpp>");
                wrap(o, "e", e, depth + 1);
                wrap(o, "lim", lim, depth + 1);
                o.push_str("</m:limUpp>");
            }
            N::D { beg, sep, end, es } => {
                o.push_str("<m:d><m:dPr>");
                o.push_str(&format!("<m:begChr m:val=\"{}\"/>", attr(beg)));
                if let Some(s) = sep {
                    o.push_str(&format!("<m:sepChr m:val=\"{}\"/>", attr(s)));
                }
                o.push_str(&format!("<m:endChr m:val=\"{}\"/>", attr(end)));
                o.push_str("</m:dPr>");
                if es.is_empty() {
                    o.push_str("<m:e/>");
                }
                for e in es {
                    wrap(o, "e", e, depth + 1);
                }
                o.push_str("</m:d>");
            }
            N::M { rows, jc } => {
                if rows.is_empty() {
                    i += 1;
                    continue;
                }
                let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
                o.push_str("<m:m><m:mPr><m:baseJc m:val=\"center\"/><m:plcHide m:val=\"1\"/><m:mcs>");
                for c in 0..ncols {
                    let j = jc.get(c).copied().unwrap_or("center");
                    o.push_str(&format!(
                        "<m:mc><m:mcPr><m:count m:val=\"1\"/><m:mcJc m:val=\"{j}\"/></m:mcPr></m:mc>"
                    ));
                }
                o.push_str("</m:mcs></m:mPr>");
                for r in rows {
                    o.push_str("<m:mr>");
                    for c in 0..ncols {
                        wrap(o, "e", r.get(c).map(|v| v.as_slice()).unwrap_or(&[]), depth + 1);
                    }
                    o.push_str("</m:mr>");
                }
                o.push_str("</m:m>");
            }
            N::Acc { chr, e } => {
                o.push_str(&format!("<m:acc><m:accPr><m:chr m:val=\"{chr}\"/></m:accPr>"));
                wrap(o, "e", e, depth + 1);
                o.push_str("</m:acc>");
            }
            N::Bar { top, e } => {
                o.push_str(&format!(
                    "<m:bar><m:barPr><m:pos m:val=\"{}\"/></m:barPr>",
                    if *top { "top" } else { "bot" }
                ));
                wrap(o, "e", e, depth + 1);
                o.push_str("</m:bar>");
            }
            N::GroupChr { chr, top, e } => {
                o.push_str(&format!(
                    "<m:groupChr><m:groupChrPr><m:chr m:val=\"{chr}\"/><m:pos m:val=\"{}\"/><m:vertJc m:val=\"{}\"/></m:groupChrPr>",
                    if *top { "top" } else { "bot" },
                    if *top { "bot" } else { "top" }
                ));
                wrap(o, "e", e, depth + 1);
                o.push_str("</m:groupChr>");
            }
            N::EqArr(rows) => {
                if !rows.is_empty() {
                    o.push_str("<m:eqArr>");
                    for r in rows {
                        wrap(o, "e", r, depth + 1);
                    }
                    o.push_str("</m:eqArr>");
                }
            }
            N::BorderBox(e) => {
                o.push_str("<m:borderBox>");
                wrap(o, "e", e, depth + 1);
                o.push_str("</m:borderBox>");
            }
        }
        i += 1;
    }
    if aln {
        run(o, "\u{200B}", &Font::default(), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(tex: &str) -> String {
        convert_body(tex, false).0
    }

    fn well_formed(xml: &str) {
        let doc = format!(
            "<root xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\" xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">{xml}</root>"
        );
        if let Err(e) = roxmltree::Document::parse(&doc) {
            panic!("not well-formed: {e}\n{xml}");
        }
    }

    #[test]
    fn letters_and_greek() {
        let x = b("x + \\alpha");
        assert!(x.contains("<m:t xml:space=\"preserve\">x</m:t>"), "{x}");
        assert!(x.contains("<m:sty m:val=\"p\"/></m:rPr><m:t xml:space=\"preserve\">+</m:t>"), "{x}");
        assert!(x.contains(">α<"), "{x}");
        let x = b("\\Gamma");
        assert!(x.contains("<m:sty m:val=\"p\"/>") && x.contains("Γ"), "{x}");
    }

    #[test]
    fn scripts() {
        assert_eq!(
            b("x^2"),
            "<m:sSup><m:e><m:r><m:t xml:space=\"preserve\">x</m:t></m:r></m:e><m:sup><m:r><m:t xml:space=\"preserve\">2</m:t></m:r></m:sup></m:sSup>"
        );
        let x = b("x_i");
        assert!(x.starts_with("<m:sSub><m:e>") && x.contains("<m:sub>"), "{x}");
        let x = b("x_i^2");
        assert!(x.starts_with("<m:sSubSup>") && x.contains("<m:sub>") && x.contains("<m:sup>"), "{x}");
        let x = b("x^{2}_{i}");
        assert!(x.starts_with("<m:sSubSup>"), "{x}");
        let x = b("f'(x)");
        assert!(x.contains("<m:sSup>") && x.contains("′"), "{x}");
        let x = b("10^{-3}");
        assert!(x.contains(">10<") && x.contains("−"), "{x}");
    }

    #[test]
    fn fractions_and_roots() {
        let x = b("\\frac{a}{b}");
        assert!(x.starts_with("<m:f><m:fPr><m:type m:val=\"bar\"/></m:fPr><m:num>"), "{x}");
        assert!(x.contains("<m:den>"));
        let x = b("\\frac12");
        assert!(x.contains("<m:num><m:r><m:t xml:space=\"preserve\">1</m:t></m:r></m:num>"), "{x}");
        let x = b("\\binom{n}{k}");
        assert!(x.contains("<m:begChr m:val=\"(\"/>") && x.contains("noBar"), "{x}");
        let x = b("{n \\choose k}");
        assert!(x.contains("noBar"), "{x}");
        let x = b("a \\over b");
        assert!(x.contains("<m:f>"), "{x}");
        let x = b("\\sqrt{x}");
        assert!(x.contains("<m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/>"), "{x}");
        let x = b("\\sqrt[3]{x}");
        assert!(x.contains("<m:deg><m:r><m:t xml:space=\"preserve\">3</m:t>"), "{x}");
    }

    #[test]
    fn nary_operators() {
        let x = b("\\sum_{i=1}^{n} i^2 = S");
        assert!(x.starts_with("<m:nary><m:naryPr><m:chr m:val=\"∑\"/><m:limLoc m:val=\"undOvr\"/></m:naryPr>"), "{x}");
        // body stops at '='
        assert!(x.contains("</m:e></m:nary><m:r><m:rPr><m:sty m:val=\"p\"/></m:rPr><m:t xml:space=\"preserve\">=</m:t>"), "{x}");
        let x = b("\\int_0^1 f(x)\\,dx");
        assert!(x.contains("∫") && x.contains("subSup"), "{x}");
        let x = b("\\oint f");
        assert!(x.contains("∮") && x.contains("<m:subHide m:val=\"1\"/><m:supHide m:val=\"1\"/>"), "{x}");
        let x = b("\\bigcup_{k} A_k");
        assert!(x.contains("⋃") && x.contains("undOvr"), "{x}");
        let x = b("\\iint");
        assert!(x.contains("∬"), "{x}");
        let x = b("\\prod\\limits_{i} x");
        assert!(x.contains("∏"));
    }

    #[test]
    fn functions_and_limits() {
        let x = b("\\sin x");
        assert!(x.starts_with("<m:func><m:fName><m:r><m:rPr><m:sty m:val=\"p\"/></m:rPr><m:t xml:space=\"preserve\">sin</m:t>"), "{x}");
        assert!(x.contains("<m:e><m:r><m:t xml:space=\"preserve\">x</m:t></m:r></m:e></m:func>"), "{x}");
        let x = b("\\lim_{x \\to 0} f(x)");
        assert!(x.contains("<m:func><m:fName><m:limLow><m:e>") && x.contains(">lim<") && x.contains("→"), "{x}");
        let x = b("\\max_{i} a_i");
        assert!(x.contains("<m:limLow>") && x.contains(">max<"), "{x}");
        let x = b("\\log(x+1)");
        assert!(x.contains("<m:func>") && x.contains("<m:begChr m:val=\"(\"/>"), "{x}");
        let x = b("\\sin^2 \\theta");
        assert!(x.contains("<m:fName><m:sSup>"), "{x}");
        let x = b("\\operatorname{rank} A");
        assert!(x.contains(">rank<") && x.contains("<m:func>"), "{x}");
        let x = b("\\exp");
        assert!(!x.contains("<m:func>") && x.contains("exp"), "{x}");
    }

    #[test]
    fn delimiters() {
        let x = b("\\left( \\frac{1}{2} \\right)");
        assert!(x.starts_with("<m:d><m:dPr><m:begChr m:val=\"(\"/><m:endChr m:val=\")\"/></m:dPr><m:e><m:f>"), "{x}");
        let x = b("\\left. x \\right|");
        assert!(x.contains("<m:begChr m:val=\"\"/><m:endChr m:val=\"|\"/>"), "{x}");
        let x = b("\\left\\{ x \\middle| y \\right\\}");
        assert!(x.contains("<m:begChr m:val=\"{\"/><m:sepChr m:val=\"|\"/><m:endChr m:val=\"}\"/>"), "{x}");
        assert_eq!(x.matches("<m:e>").count(), 2, "{x}");
        let x = b("\\left\\langle a \\right\\rangle");
        assert!(x.contains("⟨") && x.contains("⟩"), "{x}");
        let x = b("\\bigl( a \\bigr)");
        assert!(x.contains(">(<") && x.contains(">)<"), "{x}");
        // missing \right
        let (x, _) = convert_body("{\\left( a }", false);
        well_formed(&x);
    }

    #[test]
    fn matrices() {
        let x = b("\\begin{pmatrix} 1 & 2 \\\\ 3 & 4 \\end{pmatrix}");
        assert!(x.starts_with("<m:d><m:dPr><m:begChr m:val=\"(\"/>"), "{x}");
        assert!(x.contains("<m:m><m:mPr>") && x.matches("<m:mr>").count() == 2, "{x}");
        assert_eq!(x.matches("<m:mc>").count(), 2, "{x}");
        let x = b("\\begin{bmatrix} a \\end{bmatrix}");
        assert!(x.contains("<m:begChr m:val=\"[\"/>"), "{x}");
        let x = b("\\begin{vmatrix} a & b \\\\ c & d \\end{vmatrix}");
        assert!(x.contains("<m:begChr m:val=\"|\"/>"), "{x}");
        let x = b("\\begin{Bmatrix} a \\end{Bmatrix}");
        assert!(x.contains("<m:begChr m:val=\"{\"/><m:endChr m:val=\"}\"/>"), "{x}");
        let x = b("f(x) = \\begin{cases} 1 & x > 0 \\\\ 0 & \\text{otherwise} \\end{cases}");
        assert!(x.contains("<m:begChr m:val=\"{\"/><m:endChr m:val=\"\"/>") && x.contains("<m:mcJc m:val=\"left\"/>"), "{x}");
        assert!(x.contains("<m:nor/>") && x.contains("otherwise"), "{x}");
        let x = b("\\begin{matrix} a & b \\\\ c \\end{matrix}");
        // ragged rows are padded
        assert_eq!(x.matches("<m:e").count(), 4, "{x}");
        let x = b("\\begin{array}{lr} a & b \\end{array}");
        assert!(x.contains("<m:mcJc m:val=\"left\"/>") && x.contains("<m:mcJc m:val=\"right\"/>"), "{x}");
    }

    #[test]
    fn accents_and_bars() {
        let x = b("\\hat{x}");
        assert!(x.starts_with("<m:acc><m:accPr><m:chr m:val=\"\u{0302}\"/></m:accPr><m:e>"), "{x}");
        assert!(b("\\vec v").contains("\u{20D7}"));
        assert!(b("\\tilde a").contains("\u{0303}"));
        assert!(b("\\dot a").contains("\u{0307}"));
        assert!(b("\\ddot a").contains("\u{0308}"));
        assert!(b("\\bar a").contains("<m:acc>"));
        assert!(b("\\widehat{AB}").contains("<m:acc>"));
        let x = b("\\overline{AB}");
        assert!(x.starts_with("<m:bar><m:barPr><m:pos m:val=\"top\"/></m:barPr>"), "{x}");
        assert!(b("\\underline{x}").contains("<m:pos m:val=\"bot\"/>"));
        let x = b("\\underbrace{a+b}_{n}");
        assert!(x.starts_with("<m:limLow><m:e><m:groupChr>") && x.contains("⏟"), "{x}");
        let x = b("\\overbrace{a+b}^{n}");
        assert!(x.starts_with("<m:limUpp><m:e><m:groupChr>") && x.contains("⏞"), "{x}");
    }

    #[test]
    fn fonts_and_text() {
        let x = b("\\text{if } x");
        assert!(x.contains("<m:rPr><m:nor/></m:rPr><m:t xml:space=\"preserve\">if </m:t>"), "{x}");
        let x = b("\\mathrm{d}x");
        assert!(x.contains("<m:sty m:val=\"p\"/></m:rPr><m:t xml:space=\"preserve\">d</m:t>"), "{x}");
        let x = b("\\mathbf{v}");
        assert!(x.contains("<m:sty m:val=\"b\"/>"), "{x}");
        let x = b("\\boldsymbol{\\beta}");
        assert!(x.contains("<m:sty m:val=\"bi\"/>"), "{x}");
        let x = b("\\mathbb{R}");
        assert!(x.contains("<m:scr m:val=\"double-struck\"/>"), "{x}");
        let x = b("\\mathcal{L}");
        assert!(x.contains("<m:scr m:val=\"script\"/>"), "{x}");
        let x = b("\\mathfrak{g}");
        assert!(x.contains("<m:scr m:val=\"fraktur\"/>"), "{x}");
        let x = b("\\mathit{abc}");
        assert!(x.contains("<m:sty m:val=\"i\"/>"), "{x}");
        let x = b("\\textbf{bold}");
        assert!(x.contains("<w:rPr><w:b/></w:rPr>"), "{x}");
    }

    #[test]
    fn symbols_and_spacing() {
        let x = b("a \\cdot b \\times c \\pm d \\leq e \\geq f \\neq g \\approx h \\to \\infty");
        for s in ["⋅", "×", "±", "≤", "≥", "≠", "≈", "→", "∞"] {
            assert!(x.contains(s), "{s} missing in {x}");
        }
        let x = b("\\partial \\nabla \\in \\subset \\forall \\exists");
        for s in ["∂", "∇", "∈", "⊂", "∀", "∃"] {
            assert!(x.contains(s), "{s} missing in {x}");
        }
        let x = b("a\\,b\\;c\\quad d\\qquad e");
        assert!(x.contains('\u{2009}') && x.contains('\u{2003}'), "{x}");
        let x = b("a \\not\\in B");
        assert!(x.contains("∉"), "{x}");
        let x = b("a < b > c & d");
        well_formed(&x);
        assert!(x.contains("&lt;") && x.contains("&gt;"));
    }

    #[test]
    fn unknown_commands_warn() {
        let (x, w) = convert_body("\\foo{x} + 1", false);
        assert!(x.contains(">foo<"), "{x}");
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("\\foo"));
        well_formed(&x);
    }

    #[test]
    fn aligned_rows() {
        let rows = split_rows("a &= b \\\\ c &= d \\\\[2pt] e &= f \\\\");
        assert_eq!(rows.len(), 3, "{rows:?}");
        let o = aligned(&rows);
        assert!(o.xml.starts_with("<m:oMath><m:eqArr><m:e>"), "{}", o.xml);
        assert_eq!(o.xml.matches("<m:aln/>").count(), 3, "{}", o.xml);
        well_formed(&o.xml);
        // nested environments are not split
        let rows = split_rows("\\begin{pmatrix} 1 \\\\ 2 \\end{pmatrix} \\\\ x");
        assert_eq!(rows.len(), 2);
        let x = b("\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}");
        assert!(x.contains("<m:eqArr>") && x.contains("<m:aln/>"), "{x}");
    }

    #[test]
    fn wrappers() {
        let i = inline("x");
        assert!(i.xml.starts_with("<m:oMath>") && i.xml.ends_with("</m:oMath>"));
        let d = display("x");
        assert!(d.xml.starts_with("<m:oMathPara><m:oMathParaPr><m:jc m:val=\"center\"/></m:oMathParaPr><m:oMath>"));
        well_formed(&d.xml);
    }

    #[test]
    fn robustness() {
        let nasty = [
            "", "}", "{", "\\", "^", "_", "x^", "\\frac", "\\frac{", "\\left(", "\\right)", "\\begin{pmatrix}",
            "\\end{pmatrix}", "a & b \\\\ c", "\\sqrt[", "x_{_{_{}}}", "''''", "\\text{", "\\sum", "\\lim_",
            "\\begin{cases} \\end{cases}", "\\left\\{ \\right.", "\\operatorname", "\\overbrace{x}^", "\\not",
            "<&>\"'", "\\text{a $x^2$ b}", "\\mathbb", "\\big", "\\middle|", "\\over", "a \\over", "\\binom{a}",
        ];
        for n in nasty {
            let (x, _) = convert_body(n, true);
            well_formed(&x);
        }
        let deep = "{".repeat(500) + "x" + &"}".repeat(500);
        let (x, _) = convert_body(&deep, false);
        well_formed(&x);
        let deep = "\\frac{".repeat(300);
        let (x, _) = convert_body(&deep, false);
        well_formed(&x);
        let deep = "x^".repeat(300);
        let (x, _) = convert_body(&deep, false);
        well_formed(&x);
    }

    #[test]
    fn complex_expression_well_formed() {
        let tex = r"\mathcal{L}(\theta) = -\frac{1}{N}\sum_{i=1}^{N} \left[ y_i \log \hat{y}_i + (1-y_i)\log(1-\hat{y}_i) \right] + \lambda \|\theta\|_2^2, \quad \forall \theta \in \mathbb{R}^d";
        let (x, w) = convert_body(tex, false);
        well_formed(&x);
        assert!(w.is_empty(), "{w:?}");
        assert!(x.contains("<m:nary>") && x.contains("<m:d>") && x.contains("<m:acc>"));
    }

    #[test]
    fn dos_deep_scripts_and_over() {
        let deep_sup = "^{".repeat(20_000) + "x" + &"}".repeat(20_000);
        let (x, w) = convert_body(&deep_sup, false);
        well_formed(&x);
        assert!(w.iter().any(|m| m.contains("too deeply")), "{w:?}");

        let many_over = "\\over ".repeat(50_000);
        let (x, _) = convert_body(&many_over, false);
        well_formed(&x);

        let deep_text = "\\text{$".repeat(300) + "x" + &"$}".repeat(300);
        let (x, _) = convert_body(&deep_text, false);
        well_formed(&x);
    }

    #[test]
    fn aligned_empty_is_valid() {
        let o = aligned(&[]);
        assert_eq!(o.xml, "<m:oMath/>");
        well_formed(&o.xml);
    }

    #[test]
    fn nested_parens_in_functions() {
        let x = b("\\sin(f(x))");
        well_formed(&x);
        assert!(x.starts_with("<m:func>") && x.ends_with("</m:func>"), "{x}");
        assert!(x.contains(">f(x)<") || (x.contains(">f<") && x.contains(">(<") && x.contains(">x<") && x.contains(">)<")), "{x}");

        let x = b("\\sin(f(g(x) + 1) + 2)");
        well_formed(&x);
        assert!(x.starts_with("<m:func>") && x.ends_with("</m:func>"), "{x}");
    }

    #[test]
    fn nary_parens_and_unary_minus() {
        let x = b("\\sum_{i=1}^n (a_i + b_i) = S");
        well_formed(&x);
        let nary_end = x.find("</m:nary>").unwrap();
        let before = &x[..nary_end];
        let after = &x[nary_end..];
        assert!(before.contains(">+<") && before.contains(">b<"), "sum body truncated: {x}");
        assert!(after.contains(">=<") && after.contains(">S<"), "relation should terminate sum: {x}");

        let x = b("\\int_0^1 -f(x)\\,dx = 0");
        well_formed(&x);
        let nary_end = x.find("</m:nary>").unwrap();
        let before = &x[..nary_end];
        let after = &x[nary_end..];
        assert!(before.contains("−") && before.contains(">f<"), "unary minus truncated integral: {x}");
        assert!(after.contains(">=<"), "{x}");
    }

    #[test]
    fn skip_opt_preserves_intervals_and_commands() {
        let x = b("\\begin{aligned} [0, 1) &= x \\\\ [a, b] &= y \\end{aligned}");
        well_formed(&x);
        assert!(x.contains("<m:eqArr>"), "{x}");
        assert!(x.contains(">[<") && x.contains(">0<") && x.contains(">1<") && x.contains(">)<"), "{x}");
        assert!(x.contains(">a<") && x.contains(">b<") && x.contains(">]<"), "{x}");

        let x = b("\\begin{aligned}[t] a &= b \\\\ c &= d \\end{aligned}");
        well_formed(&x);
        assert!(!x.contains(">t<") && x.contains("<m:eqArr>"), "{x}");

        let x = b("\\frac{a}{b} + \\ensuremath{[0, 1)} + \\mathord{[a, b]} + \\mathrel{[c]}");
        well_formed(&x);
        assert!(x.contains(">0<") && x.contains(">1<") && x.contains(">a<") && x.contains(">c<"), "{x}");
    }

    #[test]
    fn split_rows_edge_cases() {
        let r = split_rows("a \\\\* b \\\\*[2pt] c");
        assert_eq!(r, vec!["a ", " b ", " c"]);
        let r = split_rows("\\beginning a \\\\ \\endash b");
        assert_eq!(r.len(), 2, "{r:?}");
        let r = split_rows("a % \\\\ fake { \\begin{pmatrix}\n + b \\\\ c");
        assert_eq!(r.len(), 2, "{r:?}");
        let r = split_rows("a \\% b \\\\ c");
        assert_eq!(r.len(), 2, "{r:?}");
    }

    #[test]
    fn emit_preserves_consecutive_and_trailing_alignment() {
        let (x, _) = convert_body("a && b", true);
        well_formed(&x);
        assert_eq!(x.matches("<m:aln/>").count(), 2, "{x}");

        let (x, _) = convert_body("a &", true);
        well_formed(&x);
        assert_eq!(x.matches("<m:aln/>").count(), 1, "{x}");

        let (x, _) = convert_body("a &&", true);
        well_formed(&x);
        assert_eq!(x.matches("<m:aln/>").count(), 2, "{x}");
    }

    #[test]
    fn minor_math_fidelity_fixes() {
        // digits inside \mathbb / \mathsf / \mathtt keep upright style
        for (tex, scr) in [("\\mathbb{1}", "double-struck"), ("\\mathsf{0}", "sans-serif"), ("\\mathtt{2}", "monospace")] {
            let x = b(tex);
            assert!(x.contains(&format!("<m:scr m:val=\"{scr}\"/>")) && x.contains("<m:sty m:val=\"p\"/>"), "{tex} -> {x}");
        }
        // \limits / \nolimits on functions
        let x = b("\\lim\\nolimits_{x \\to 0} f(x)");
        assert!(x.contains("<m:sSub>") && !x.contains("<m:limLow>"), "{x}");
        let x = b("\\sin\\limits_{x} y");
        assert!(x.contains("<m:limLow>"), "{x}");
        // \not{a = b} does not drop = b
        let x = b("\\not{a = b}");
        assert!(x.contains("\u{0338}") && x.contains(">=<") && x.contains(">b<"), "{x}");
        // \mathnormal uses default math italic (no sty="p")
        let x = b("\\mathnormal{x}");
        assert!(!x.contains("<m:sty m:val=\"p\"/>") && x.contains(">x<"), "{x}");
        // 5+ primes and font on primes
        let x = b("f'''''");
        assert!(x.contains("′′′′′"), "{x}");
        let x = b("\\mathbf{f'}");
        assert!(x.contains("<m:sty m:val=\"b\"/></m:rPr><m:t xml:space=\"preserve\">′</m:t>"), "{x}");
        // atom_with_scripts preserves existing subscript
        let x = b("\\sin x_a_b");
        assert!(x.contains("<m:sub><m:r><m:t xml:space=\"preserve\">ab</m:t></m:r></m:sub>"), "{x}");
        // text_nodes dashes on all segments & escaped/nested $
        let x = b("\\text{a--b --- $x + \\$1$ c--d}");
        well_formed(&x);
        assert!(x.contains("a–b — ") && x.contains(" c–d") && x.contains(">$<"), "{x}");
        // \kern / \mkern only consume the dimension, not the following identifier
        let x = b("a \\kern 3pt b + c \\mkern -2mu d");
        well_formed(&x);
        assert!(x.contains(">ab<") && x.contains(">cd<"), "{x}");
    }
}
