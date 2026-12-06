//! DOCX -> LaTeX (built-in reader).
//!
//! The document is read with `zip` + `roxmltree`, converted into a flat list of blocks
//! (paragraphs, tables, code blocks, raw commands), and then rendered to LaTeX. Rendering does the
//! context-sensitive work: list nesting/continuation, grouping of quotes and centred paragraphs,
//! attaching captions to figures and tables, and the title block.
//!
//! Styles are recognised by their *name* in `word/styles.xml` (built-in names such as
//! "heading 1" are stored in English even in localized Word), following `w:basedOn` chains, so
//! custom and localized style ids work.

use crate::{needs_xelatex, omml2tex, ImportResult};
use once_cell::sync::Lazy;
use regex::Regex;
use roxmltree::{Document, Node};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

const XML_OPTS: roxmltree::ParsingOptions = roxmltree::ParsingOptions {
    allow_dtd: false,
    nodes_limit: 2_000_000,
};
const MAX_TOTAL_BYTES: u64 = 256 << 20;
const MAX_XML_PART: u64 = 50 << 20;
const MAX_MEDIA_PART: u64 = 50 << 20;
const INIT_READ_CAP: u64 = 64 * 1024;
const MAX_IMAGES: usize = 500;
const MAX_WARNINGS: usize = 200;
const MAX_INLINE_DEPTH: u32 = 128;
const MAX_TABLE_COLS: usize = 128;
const MAX_ILVL: u32 = 8;
const MAX_LIST_START: u32 = 999_999;

const EXTRACTABLE_IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "webp", "pdf", "eps", "emf", "wmf", "svg", "tif", "tiff",
];

// ---------------------------------------------------------------------------------------------
// XML helpers
// ---------------------------------------------------------------------------------------------

fn is_w_ns(n: Node) -> bool {
    matches!(n.tag_name().namespace(), Some(u) if u.ends_with("wordprocessingml/2006/main") || u.ends_with("/wordprocessingml/main"))
}

fn is_m_ns(n: Node) -> bool {
    matches!(n.tag_name().namespace(), Some(u) if u.ends_with("officeDocument/2006/math") || u.ends_with("officeDocument/math"))
}

fn is_w(n: Node, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && is_w_ns(n)
}

fn is_m(n: Node, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && is_m_ns(n)
}

fn local<'a>(n: Node<'a, '_>) -> &'a str {
    n.tag_name().name()
}

fn wchild<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is_w(*c, name))
}

fn child_local<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

/// Attribute by local name, whatever its namespace.
fn attr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name).map(|a| a.value())
}

fn wval<'a>(n: Node<'a, '_>, child: &str) -> Option<&'a str> {
    wchild(n, child).and_then(|c| attr(c, "val"))
}

fn on_off(n: Option<Node>) -> Option<bool> {
    n.map(|e| !matches!(attr(e, "val"), Some("0") | Some("false") | Some("off") | Some("none")))
}

fn elements<'a, 'i>(n: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(|c| c.is_element())
}

fn bytes_to_string(b: Vec<u8>) -> String {
    if b.len() >= 2 && ((b[0] == 0xFF && b[1] == 0xFE) || (b[0] == 0xFE && b[1] == 0xFF)) {
        let le = b[0] == 0xFF;
        let units: Vec<u16> = b[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let mut s = match String::from_utf8(b) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    if s.starts_with('\u{FEFF}') {
        s.drain(..'\u{FEFF}'.len_utf8());
    }
    s
}

fn is_windows_reserved_stem(s: &str) -> bool {
    let head = s.split('.').next().unwrap_or(s).trim_end_matches(['.', ' ']);
    matches!(
        head.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn validate_media_dir(media_dir: &str) -> anyhow::Result<String> {
    if media_dir.is_empty() {
        return Ok(String::new());
    }
    if media_dir.starts_with(['/', '\\']) || media_dir.contains('\0') {
        anyhow::bail!("invalid media_dir {:?}: must be a relative path inside out_dir", media_dir);
    }
    let p = Path::new(media_dir);
    if p.is_absolute() {
        anyhow::bail!("invalid media_dir {:?}: must be a relative path inside out_dir", media_dir);
    }
    for comp in p.components() {
        if !matches!(comp, Component::Normal(_)) {
            anyhow::bail!("invalid media_dir {:?}: disallowed path component", media_dir);
        }
    }
    let trimmed = media_dir.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        anyhow::bail!("invalid media_dir {:?}: empty path", media_dir);
    }
    let mut parts = Vec::new();
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') || seg.ends_with(['.', ' ']) || is_windows_reserved_stem(seg) {
            anyhow::bail!("invalid media_dir {:?}: unsafe path segment {:?}", media_dir, seg);
        }
        parts.push(seg);
    }
    Ok(parts.join("/"))
}

// ---------------------------------------------------------------------------------------------
// Package access
// ---------------------------------------------------------------------------------------------

struct Package {
    zip: zip::ZipArchive<File>,
    /// lower-case name -> actual name
    names: HashMap<String, String>,
    /// cumulative decompressed bytes read across this archive
    total_read: u64,
}

impl Package {
    fn open(path: &Path) -> anyhow::Result<Self> {
        let f = File::open(path).map_err(|e| anyhow::anyhow!("cannot open {}: {e}", path.display()))?;
        let zip = zip::ZipArchive::new(f).map_err(|e| anyhow::anyhow!("{} is not a valid .docx file (zip error: {e})", path.display()))?;
        let mut names = HashMap::new();
        for n in zip.file_names().flatten() {
            let key = n.replace('\\', "/").trim_start_matches('/').to_ascii_lowercase();
            names.insert(key, n.to_string());
        }
        Ok(Self { zip, names, total_read: 0 })
    }

    fn read_limited(&mut self, name: &str, max_part: u64) -> Option<Vec<u8>> {
        let remaining = MAX_TOTAL_BYTES.saturating_sub(self.total_read);
        let cap = max_part.min(remaining);
        if cap == 0 {
            return None;
        }
        let actual = self.names.get(&name.trim_start_matches('/').to_ascii_lowercase())?.clone();
        let f = self.zip.by_name(&actual).ok()?;
        let mut buf = Vec::with_capacity(f.size().min(INIT_READ_CAP).min(cap) as usize);
        f.take(cap + 1).read_to_end(&mut buf).ok()?;
        self.total_read = self.total_read.saturating_add(buf.len() as u64);
        if buf.len() as u64 > cap {
            return None;
        }
        Some(buf)
    }

    fn read_media(&mut self, name: &str) -> Option<Vec<u8>> {
        self.read_limited(name, MAX_MEDIA_PART)
    }

    fn read_str(&mut self, name: &str) -> Option<String> {
        self.read_limited(name, MAX_XML_PART).map(bytes_to_string)
    }
}

#[derive(Debug, Clone)]
struct Rel {
    target: String,
    external: bool,
    rtype: String,
}

fn parse_rels(xml: &str) -> HashMap<String, Rel> {
    let mut map = HashMap::new();
    if let Ok(doc) = Document::parse_with_options(xml, XML_OPTS) {
        for r in doc.descendants().filter(|n| n.is_element() && local(*n) == "Relationship") {
            if let (Some(id), Some(target)) = (attr(r, "Id"), attr(r, "Target")) {
                map.insert(
                    id.to_string(),
                    Rel {
                        target: target.to_string(),
                        external: attr(r, "TargetMode").map(|m| m.eq_ignore_ascii_case("external")).unwrap_or(false),
                        rtype: attr(r, "Type").unwrap_or("").to_string(),
                    },
                );
            }
        }
    }
    map
}

fn rels_path_for(part: &str) -> String {
    let dir = dir_of(part);
    let file_name = part.rsplit('/').next().unwrap_or(part);
    if dir.is_empty() {
        format!("_rels/{file_name}.rels")
    } else {
        format!("{dir}/_rels/{file_name}.rels")
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolve a relationship target relative to the directory of the source part.
fn resolve_part(base_dir: &str, target: &str) -> String {
    let target = percent_decode(target.trim());
    let joined = if let Some(t) = target.strip_prefix('/') {
        t.to_string()
    } else if base_dir.is_empty() {
        target
    } else {
        format!("{base_dir}/{target}")
    };
    let mut parts: Vec<&str> = vec![];
    for p in joined.split(['/', '\\']) {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

fn dir_of(part: &str) -> &str {
    match part.rfind('/') {
        Some(i) => &part[..i],
        None => "",
    }
}

// ---------------------------------------------------------------------------------------------
// Styles
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct RProps {
    b: Option<bool>,
    i: Option<bool>,
    u: Option<bool>,
    strike: Option<bool>,
    sup: Option<bool>,
    sub: Option<bool>,
    sc: Option<bool>,
    mono: Option<bool>,
    vanish: Option<bool>,
}

impl RProps {
    fn or(self, o: RProps) -> RProps {
        RProps {
            b: self.b.or(o.b),
            i: self.i.or(o.i),
            u: self.u.or(o.u),
            strike: self.strike.or(o.strike),
            sup: self.sup.or(o.sup),
            sub: self.sub.or(o.sub),
            sc: self.sc.or(o.sc),
            mono: self.mono.or(o.mono),
            vanish: self.vanish.or(o.vanish),
        }
    }
}

const MONO_FONTS: &[&str] = &[
    "courier", "consolas", "lucida console", "lucida sans typewriter", "menlo", "monaco", "source code", "fira code",
    "fira mono", "dejavu sans mono", "liberation mono", "cascadia", "sf mono", "sfmono", "inconsolata", "roboto mono",
    "jetbrains mono", "ubuntu mono", "monospace", "andale mono", "noto mono", "noto sans mono", "pt mono", "hack",
    "ibm plex mono", "ocr a", "letter gothic",
];

fn is_mono_font(f: &str) -> bool {
    let f = f.to_ascii_lowercase();
    MONO_FONTS.iter().any(|m| f.starts_with(m)) || f.ends_with(" mono")
}

fn parse_rpr(rpr: Node) -> RProps {
    let mut p = RProps {
        b: on_off(wchild(rpr, "b")),
        i: on_off(wchild(rpr, "i")),
        u: wchild(rpr, "u").map(|u| !matches!(attr(u, "val"), Some("none") | Some("0"))),
        strike: on_off(wchild(rpr, "strike")).or(on_off(wchild(rpr, "dstrike"))),
        sc: on_off(wchild(rpr, "smallCaps")),
        vanish: on_off(wchild(rpr, "vanish")),
        ..Default::default()
    };
    if let Some(v) = wval(rpr, "vertAlign") {
        p.sup = Some(v == "superscript");
        p.sub = Some(v == "subscript");
    }
    if let Some(f) = wchild(rpr, "rFonts") {
        if let Some(name) = attr(f, "ascii").or(attr(f, "hAnsi")) {
            p.mono = Some(is_mono_font(name));
        }
    }
    p
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum CapHint {
    Table,
    Figure,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum PKind {
    #[default]
    Normal,
    Heading(u8),
    Title,
    Subtitle,
    Author,
    Date,
    Abstract,
    Quote,
    Caption(CapHint),
    Code,
    TocEntry,
    Skip,
    ListPara,
}

fn kind_from_name(name: &str) -> Option<PKind> {
    let n = name.trim().to_ascii_lowercase();
    if let Some(l) = n.strip_prefix("heading ") {
        if let Ok(l) = l.trim().parse::<u8>() {
            if (1..=9).contains(&l) {
                return Some(PKind::Heading(l));
            }
        }
    }
    if let Some(l) = n.strip_prefix("toc ") {
        if l.trim().parse::<u8>().is_ok() {
            return Some(PKind::TocEntry);
        }
    }
    Some(match n.as_str() {
        "title" => PKind::Title,
        "subtitle" => PKind::Subtitle,
        "author" => PKind::Author,
        "date" => PKind::Date,
        "abstract" => PKind::Abstract,
        "abstract title" | "toc heading" => PKind::Skip,
        "quote" | "intense quote" | "block text" | "block quotation" => PKind::Quote,
        "caption" => PKind::Caption(CapHint::Unknown),
        "table caption" => PKind::Caption(CapHint::Table),
        "image caption" | "figure caption" => PKind::Caption(CapHint::Figure),
        "source code" | "html preformatted" | "plain text" | "code" | "macro text" | "code block" => PKind::Code,
        _ if n.starts_with("list") => PKind::ListPara,
        _ => return None,
    })
}

#[derive(Debug, Clone, Default)]
struct Style {
    name: String,
    based_on: Option<String>,
    rpr: RProps,
    num_id: Option<String>,
    ilvl: Option<u32>,
    outline: Option<u32>,
    jc: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct ResolvedStyle {
    rpr: RProps,
    kind: PKind,
    num_id: Option<String>,
    ilvl: Option<u32>,
    jc: Option<String>,
    is_link_style: bool,
    is_code_style: bool,
}

#[derive(Default)]
struct Styles {
    map: HashMap<String, Style>,
    resolved: HashMap<String, ResolvedStyle>,
    default_para: Option<String>,
    doc_rpr: RProps,
}

impl Styles {
    fn parse(xml: Option<&str>) -> Styles {
        let mut s = Styles::default();
        let Some(xml) = xml else { return s };
        let Ok(doc) = Document::parse_with_options(xml, XML_OPTS) else { return s };
        for st in doc.root_element().children().filter(|c| is_w(*c, "style")) {
            let Some(id) = attr(st, "styleId") else { continue };
            let ppr = wchild(st, "pPr");
            let numpr = ppr.and_then(|p| wchild(p, "numPr"));
            let style = Style {
                name: wval(st, "name").unwrap_or(id).to_string(),
                based_on: wval(st, "basedOn").map(str::to_string),
                rpr: wchild(st, "rPr").map(parse_rpr).unwrap_or_default(),
                num_id: numpr.and_then(|n| wval(n, "numId")).map(str::to_string),
                ilvl: numpr.and_then(|n| wval(n, "ilvl")).and_then(|v| v.parse::<u32>().ok()).map(|v| v.min(MAX_ILVL)),
                outline: ppr.and_then(|p| wval(p, "outlineLvl")).and_then(|v| v.parse().ok()),
                jc: ppr.and_then(|p| wval(p, "jc")).map(str::to_string),
            };
            if attr(st, "type") == Some("paragraph") && matches!(attr(st, "default"), Some("1") | Some("true")) {
                s.default_para = Some(id.to_string());
            }
            s.map.insert(id.to_string(), style);
        }
        if let Some(rpr) = doc
            .descendants()
            .find(|n| is_w(*n, "rPrDefault"))
            .and_then(|d| wchild(d, "rPr"))
        {
            s.doc_rpr = parse_rpr(rpr);
        }
        let ids: Vec<String> = s.map.keys().cloned().collect();
        for id in ids {
            let res = s.resolve_uncached(&id);
            s.resolved.insert(id, res);
        }
        s
    }

    fn chain<'s>(&'s self, id: &'s str) -> Vec<&'s Style> {
        let mut v = vec![];
        let mut cur: Option<&str> = Some(id);
        while let Some(c) = cur {
            if v.len() > 24 {
                break;
            }
            match self.map.get(c) {
                Some(s) => {
                    v.push(s);
                    cur = s.based_on.as_deref();
                }
                None => break,
            }
        }
        v
    }

    fn resolve_uncached(&self, id: &str) -> ResolvedStyle {
        let chain = self.chain(id);
        let rpr = chain.iter().fold(RProps::default(), |acc, s| acc.or(s.rpr));
        let mut kind = PKind::Normal;
        let mut found_kind = false;
        for s in &chain {
            if let Some(k) = kind_from_name(&s.name) {
                kind = k;
                found_kind = true;
                break;
            }
        }
        if !found_kind {
            for s in &chain {
                if let Some(l) = s.outline {
                    if l < 9 {
                        kind = PKind::Heading(l as u8 + 1);
                        break;
                    }
                }
            }
        }
        let mut num_id = None;
        let mut ilvl = None;
        for s in &chain {
            if num_id.is_none() {
                num_id = s.num_id.clone();
            }
            if ilvl.is_none() {
                ilvl = s.ilvl;
            }
        }
        let jc = chain.iter().find_map(|s| s.jc.clone());
        let is_link_style = chain.iter().any(|s| {
            let n = s.name.to_ascii_lowercase();
            n == "hyperlink" || n == "followedhyperlink"
        });
        let is_code_style = chain.iter().any(|s| {
            let n = s.name.to_ascii_lowercase();
            n.contains("verbatim") || n.contains("code")
        });
        ResolvedStyle { rpr, kind, num_id, ilvl, jc, is_link_style, is_code_style }
    }

    fn rpr(&self, id: &str) -> RProps {
        self.resolved.get(id).map(|r| r.rpr).unwrap_or_default()
    }

    fn kind(&self, id: &str) -> PKind {
        self.resolved.get(id).map(|r| r.kind).unwrap_or(PKind::Normal)
    }

    fn is_link_style(&self, id: &str) -> bool {
        self.resolved.get(id).map(|r| r.is_link_style).unwrap_or(false)
    }

    fn is_code_style(&self, id: &str) -> bool {
        self.resolved.get(id).map(|r| r.is_code_style).unwrap_or(false)
    }

    fn num(&self, id: &str) -> (Option<String>, Option<u32>) {
        match self.resolved.get(id) {
            Some(r) => (r.num_id.clone(), r.ilvl),
            None => (None, None),
        }
    }

    fn jc(&self, id: &str) -> Option<String> {
        self.resolved.get(id).and_then(|r| r.jc.clone())
    }
}

// ---------------------------------------------------------------------------------------------
// Numbering
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Lvl {
    fmt: String,
    start: u32,
    text: String,
}

type NumLevelOverrides = HashMap<u32, (Option<u32>, Option<Lvl>)>;

#[derive(Default)]
struct Numbering {
    /// numId -> (abstractNumId, ilvl -> (startOverride, lvl override))
    nums: HashMap<String, (String, NumLevelOverrides)>,
    /// abstractNumId -> (levels, numStyleLink)
    abs: HashMap<String, (HashMap<u32, Lvl>, Option<String>)>,
}

fn parse_lvl(l: Node) -> Lvl {
    Lvl {
        fmt: wval(l, "numFmt").unwrap_or("decimal").to_string(),
        start: wval(l, "start").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).min(MAX_LIST_START),
        text: wval(l, "lvlText").unwrap_or("").to_string(),
    }
}

impl Numbering {
    fn parse(xml: Option<&str>) -> Numbering {
        let mut n = Numbering::default();
        let Some(xml) = xml else { return n };
        let Ok(doc) = Document::parse_with_options(xml, XML_OPTS) else { return n };
        for a in doc.root_element().children().filter(|c| is_w(*c, "abstractNum")) {
            let Some(id) = attr(a, "abstractNumId") else { continue };
            let mut lvls = HashMap::new();
            for l in a.children().filter(|c| is_w(*c, "lvl")) {
                let il: u32 = attr(l, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
                if il <= MAX_ILVL {
                    lvls.insert(il, parse_lvl(l));
                }
            }
            let link = wval(a, "numStyleLink").map(str::to_string);
            n.abs.insert(id.to_string(), (lvls, link));
        }
        for num in doc.root_element().children().filter(|c| is_w(*c, "num")) {
            let Some(id) = attr(num, "numId") else { continue };
            let Some(abs) = wval(num, "abstractNumId") else { continue };
            let mut ov = HashMap::new();
            for o in num.children().filter(|c| is_w(*c, "lvlOverride")) {
                let il: u32 = attr(o, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
                if il <= MAX_ILVL {
                    let start = wval(o, "startOverride").and_then(|v| v.parse::<u32>().ok()).map(|v| v.min(MAX_LIST_START));
                    let lvl = wchild(o, "lvl").map(parse_lvl);
                    ov.insert(il, (start, lvl));
                }
            }
            n.nums.insert(id.to_string(), (abs.to_string(), ov));
        }
        n
    }

    fn lvl(&self, styles: &Styles, num_id: &str, ilvl: u32) -> Option<Lvl> {
        let ilvl = ilvl.min(MAX_ILVL);
        let (abs, ov) = self.nums.get(num_id)?;
        let mut abs_id = abs.as_str();
        let mut base: Option<Lvl> = None;
        for _ in 0..4 {
            let Some((lvls, link)) = self.abs.get(abs_id) else { break };
            if let Some(l) = lvls.get(&ilvl) {
                base = Some(l.clone());
                break;
            }
            // numStyleLink: the style's numPr points to another num
            let Some(link) = link.as_deref() else { break };
            let (Some(sid), _) = styles.num(link) else { break };
            let Some((a2, _)) = self.nums.get(&sid) else { break };
            abs_id = a2.as_str();
        }
        let (start_ov, lvl_ov) = ov.get(&ilvl).map(|(s, l)| (*s, l.as_ref())).unwrap_or((None, None));
        let mut l = match (lvl_ov, base) {
            (Some(lo), _) => lo.clone(),
            (None, Some(b)) => b,
            (None, None) => return None,
        };
        if let Some(s) = start_ov {
            l.start = s.min(MAX_LIST_START);
        }
        Some(l)
    }
}

// ---------------------------------------------------------------------------------------------
// Intermediate representation
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Fmt {
    b: bool,
    i: bool,
    u: bool,
    s: bool,
    sup: bool,
    sub: bool,
    sc: bool,
    tt: bool,
}

#[derive(Debug, Clone)]
enum Inl {
    /// LaTeX (already escaped) with formatting; raw text in code paragraphs.
    Txt(Fmt, String),
    Break,
    PageBreak,
    Display(String),
    Image(String),
    Note(String),
}

struct Buf {
    items: Vec<Inl>,
    serial: u64,
    last_char: char,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone)]
struct Para {
    kind: PKind,
    items: Vec<Inl>,
    align: Align,
    list: Option<(String, u32)>,
    cont: bool,
    caption: Option<String>,
}

#[derive(Debug, Clone)]
struct TableBlock {
    spec: String,
    lines: Vec<String>,
    head_lines: usize,
    nrows: usize,
    caption: Option<String>,
    after: String,
}

#[derive(Debug, Clone)]
enum Block {
    Para(Para),
    Raw(String),
    Table(TableBlock),
    Code(String),
}

#[derive(PartialEq)]
enum Phase {
    Instr,
    Result,
}

enum FKind {
    Plain,
    Link(String),
    Toc,
}

struct Field {
    instr: String,
    phase: Phase,
    kind: FKind,
    serial: u64,
    start: usize,
    counted_link: bool,
}

/// Paragraph context for run formatting.
#[derive(Clone, Copy)]
struct PCtx {
    para_rpr: RProps,
    use_para_rpr: bool,
    no_bold: bool,
}

#[derive(Clone, Copy, Default)]
struct Mode {
    table: bool,
    no_notes: bool,
    thanks: bool,
    single_line: bool,
}

// ---------------------------------------------------------------------------------------------
// Text escaping
// ---------------------------------------------------------------------------------------------

/// Unicode code points (besides ASCII) that pdflatex (T1 + TS1 + utf8 input) can typeset in text.
static PDFLATEX_SAFE: &[u32] = &[
    0x00A0, 0x00A1, 0x00A2, 0x00A3, 0x00A4, 0x00A5, 0x00A6, 0x00A7, 0x00A8, 0x00A9, 0x00AA, 0x00AB, 0x00AC, 0x00AD, 0x00AE,
    0x00AF, 0x00B0, 0x00B1, 0x00B2, 0x00B3, 0x00B4, 0x00B5, 0x00B6, 0x00B7, 0x00B8, 0x00B9, 0x00BA, 0x00BB, 0x00BC, 0x00BD,
    0x00BE, 0x00BF, 0x00C0, 0x00C1, 0x00C2, 0x00C3, 0x00C4, 0x00C5, 0x00C6, 0x00C7, 0x00C8, 0x00C9, 0x00CA, 0x00CB, 0x00CC,
    0x00CD, 0x00CE, 0x00CF, 0x00D0, 0x00D1, 0x00D2, 0x00D3, 0x00D4, 0x00D5, 0x00D6, 0x00D7, 0x00D8, 0x00D9, 0x00DA, 0x00DB,
    0x00DC, 0x00DD, 0x00DE, 0x00DF, 0x00E0, 0x00E1, 0x00E2, 0x00E3, 0x00E4, 0x00E5, 0x00E6, 0x00E7, 0x00E8, 0x00E9, 0x00EA,
    0x00EB, 0x00EC, 0x00ED, 0x00EE, 0x00EF, 0x00F0, 0x00F1, 0x00F2, 0x00F3, 0x00F4, 0x00F5, 0x00F6, 0x00F7, 0x00F8, 0x00F9,
    0x00FA, 0x00FB, 0x00FC, 0x00FD, 0x00FE, 0x00FF, 0x0100, 0x0101, 0x0102, 0x0103, 0x0104, 0x0105, 0x0106, 0x0107, 0x0108,
    0x0109, 0x010A, 0x010B, 0x010C, 0x010D, 0x010E, 0x010F, 0x0110, 0x0111, 0x0112, 0x0113, 0x0114, 0x0115, 0x0116, 0x0117,
    0x0118, 0x0119, 0x011A, 0x011B, 0x011C, 0x011D, 0x011E, 0x011F, 0x0120, 0x0121, 0x0122, 0x0123, 0x0124, 0x0125, 0x0128,
    0x0129, 0x012A, 0x012B, 0x012C, 0x012D, 0x012E, 0x012F, 0x0130, 0x0131, 0x0132, 0x0133, 0x0134, 0x0135, 0x0136, 0x0137,
    0x0139, 0x013A, 0x013B, 0x013C, 0x013D, 0x013E, 0x0141, 0x0142, 0x0143, 0x0144, 0x0145, 0x0146, 0x0147, 0x0148, 0x014A,
    0x014B, 0x014C, 0x014D, 0x014E, 0x014F, 0x0150, 0x0151, 0x0152, 0x0153, 0x0154, 0x0155, 0x0156, 0x0157, 0x0158, 0x0159,
    0x015A, 0x015B, 0x015C, 0x015D, 0x015E, 0x015F, 0x0160, 0x0161, 0x0162, 0x0163, 0x0164, 0x0165, 0x0168, 0x0169, 0x016A,
    0x016B, 0x016C, 0x016D, 0x016E, 0x016F, 0x0170, 0x0171, 0x0172, 0x0173, 0x0174, 0x0175, 0x0176, 0x0177, 0x0178, 0x0179,
    0x017A, 0x017B, 0x017C, 0x017D, 0x017E, 0x0192, 0x01C4, 0x01C5, 0x01C6, 0x01C7, 0x01C8, 0x01C9, 0x01CA, 0x01CB, 0x01CC,
    0x01CD, 0x01CE, 0x01CF, 0x01D0, 0x01D1, 0x01D2, 0x01D3, 0x01D4, 0x01E2, 0x01E3, 0x01E6, 0x01E7, 0x01E8, 0x01E9, 0x01EA,
    0x01EB, 0x01F0, 0x01F4, 0x01F5, 0x0218, 0x0219, 0x021A, 0x021B, 0x0232, 0x0233, 0x0237, 0x02C7, 0x02D8, 0x02D9, 0x02DB,
    0x02DD, 0x0E3F, 0x1E02, 0x1E03, 0x1E0D, 0x1E1E, 0x1E1F, 0x1E20, 0x1E21, 0x1E25, 0x1E30, 0x1E31, 0x1E37, 0x1E43, 0x1E45,
    0x1E47, 0x1E5B, 0x1E63, 0x1E6D, 0x1E8E, 0x1E8F, 0x1E90, 0x1E91, 0x1E9E, 0x1EF2, 0x1EF3, 0x200C, 0x2010, 0x2011, 0x2012,
    0x2013, 0x2014, 0x2015, 0x2016, 0x2018, 0x2019, 0x201A, 0x201C, 0x201D, 0x201E, 0x2020, 0x2021, 0x2022, 0x2030, 0x2031,
    0x2039, 0x203A, 0x203B, 0x203D, 0x2044, 0x204E, 0x2052, 0x20A1, 0x20A4, 0x20A6, 0x20A9, 0x20AB, 0x20AC, 0x20B1, 0x2103,
    0x2116, 0x2117, 0x211E, 0x2120, 0x2122, 0x2126, 0x2127, 0x212E, 0x2190, 0x2191, 0x2192, 0x2193, 0x2329, 0x232A, 0x2422,
    0x2423, 0x25E6, 0x25EF, 0x266A, 0x27E8, 0x27E9, 0x3008, 0x3009, 0xFB00, 0xFB01, 0xFB02, 0xFB03, 0xFB04, 0xFB05, 0xFB06,
    0xFEFF,
];

fn pdflatex_safe_char(c: char) -> bool {
    (c as u32) < 0x80 || PDFLATEX_SAFE.binary_search(&(c as u32)).is_ok()
}

fn emitted_tail(c: char) -> char {
    match c {
        '\u{2010}'..='\u{2015}' => '-',
        '\u{2018}' | '\u{201C}' => '`',
        '\u{2019}' | '\u{201D}' => '\'',
        c => c,
    }
}

/// Escape plain text for LaTeX text mode. `prev` is the previous source character (used for
/// straight double quotes and for breaking TeX ligatures such as `--`, `<<`, `,,`).
/// Returns `true` when math symbols (`$\alpha$` ...) were emitted (amsmath/amssymb needed).
pub(crate) fn escape_text_into(s: &str, out: &mut String, prev: &mut char) -> bool {
    let mut math = false;
    for c in s.chars() {
        // Strip C0 controls (except tab/newline/cr), DEL (0x7F), C1 controls (0x80..=0x9F),
        // and invisible format chars without disturbing `*prev`.
        if matches!(c, '\u{200B}' | '\u{FEFF}' | '\u{200E}' | '\u{200F}' | '\u{2060}' | '\u{200D}')
            || (!matches!(c, '\t' | '\n' | '\r') && c.is_control())
        {
            continue;
        }
        let open_quote = c == '"' && (prev.is_whitespace() || matches!(*prev, '(' | '[' | '{' | '\u{0}' | '\u{2018}' | '\u{201C}'));
        let head = match c {
            '\u{2010}'..='\u{2015}' => '-',
            '\u{2018}' | '\u{201C}' => '`',
            '\u{2019}' | '\u{201D}' => '\'',
            '"' => if open_quote { '`' } else { '\'' },
            other => other,
        };
        let tail = emitted_tail(*prev);
        if matches!(head, '-' | '<' | '>' | ',' | '`' | '\'') && tail == head {
            out.push_str("{}");
        }
        if head == '`' && matches!(tail, '!' | '?') {
            out.push_str("{}");
        }
        let next_prev = match c {
            '\\' => {
                out.push_str("\\textbackslash{}");
                c
            }
            '{' => {
                out.push_str("\\{");
                c
            }
            '}' => {
                out.push_str("\\}");
                c
            }
            '#' | '$' | '%' | '&' | '_' => {
                out.push('\\');
                out.push(c);
                c
            }
            '~' => {
                out.push_str("\\textasciitilde{}");
                c
            }
            '^' => {
                out.push_str("\\textasciicircum{}");
                c
            }
            '"' => {
                if open_quote {
                    out.push_str("``");
                    '\u{201C}'
                } else {
                    out.push_str("''");
                    '\u{201D}'
                }
            }
            '\t' | '\n' | '\r' => {
                out.push(' ');
                ' '
            }
            '\u{A0}' => {
                out.push('~');
                ' '
            }
            '\u{AD}' => {
                out.push_str("\\-");
                c
            }
            '\u{2010}' | '\u{2011}' => {
                out.push('-');
                c
            }
            '\u{2012}' | '\u{2013}' => {
                out.push_str("--");
                c
            }
            '\u{2014}' | '\u{2015}' => {
                out.push_str("---");
                c
            }
            '\u{2018}' => {
                out.push('`');
                c
            }
            '\u{2019}' => {
                out.push('\'');
                c
            }
            '\u{201C}' => {
                out.push_str("``");
                c
            }
            '\u{201D}' => {
                out.push_str("''");
                c
            }
            '\u{2026}' => {
                out.push_str("\\ldots{}");
                c
            }
            '\u{2009}' | '\u{202F}' | '\u{2006}' | '\u{200A}' => {
                out.push_str("\\,");
                ' '
            }
            '\u{2000}' | '\u{2002}' => {
                out.push_str("\\enspace{}");
                ' '
            }
            '\u{2001}' | '\u{2003}' => {
                out.push_str("\\quad{}");
                ' '
            }
            '\u{2004}' | '\u{2005}' | '\u{2007}' | '\u{2008}' => {
                out.push(' ');
                ' '
            }
            c if pdflatex_safe_char(c) => {
                out.push(c);
                c
            }
            c => match omml2tex::symbol(c) {
                Some(sym) => {
                    if ends_with_math(out) {
                        // merge with the previous inline formula: `$\alpha\beta$`, never `$$`
                        out.pop();
                        omml2tex::push_tex(out, sym);
                    } else {
                        out.push('$');
                        out.push_str(sym);
                    }
                    out.push('$');
                    math = true;
                    c
                }
                None => {
                    out.push(c);
                    c
                }
            },
        };
        *prev = next_prev;
    }
    math
}

/// Does `s` end with the closing `$` of inline math (not an escaped `\$`)?
fn ends_with_math(s: &str) -> bool {
    if !s.ends_with('$') {
        return false;
    }
    let n = s.as_bytes()[..s.len() - 1].iter().rev().take_while(|b| **b == b'\\').count();
    n % 2 == 0
}

fn escape_text(s: &str) -> String {
    let mut out = String::new();
    let mut prev = ' ';
    escape_text_into(s, &mut out, &mut prev);
    out
}

fn is_safe_url(u: &str) -> bool {
    let cleaned: String = u.trim().chars().filter(|c| !c.is_control()).collect();
    let lower = cleaned.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("ftp://")
}

/// Escape a URL for the first argument of `\href`.
fn escape_url(u: &str) -> String {
    let mut out = String::new();
    for c in u.trim().chars() {
        match c {
            '%' | '#' | '&' | '_' | '~' => {
                out.push('\\');
                out.push(c);
            }
            '$' => out.push_str("\\%24"),
            '\\' => out.push('/'),
            '{' => out.push_str("\\%7B"),
            '}' => out.push_str("\\%7D"),
            ' ' => out.push_str("\\%20"),
            '^' => out.push_str("\\%5E"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Symbol-font characters (`w:sym w:font="Symbol"`) to Unicode.
fn symbol_font_char(code: u32) -> Option<char> {
    let code = if code >= 0xF000 { code - 0xF000 } else { code };
    let greek = |c: u8| -> Option<char> {
        let s = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
        let idx = (c.to_ascii_lowercase() - b'a') as usize;
        let ch = s.chars().nth(idx)?;
        if c.is_ascii_uppercase() {
            ch.to_uppercase().next()
        } else {
            Some(ch)
        }
    };
    match code {
        0x41..=0x5A | 0x61..=0x7A => greek(code as u8),
        0x20..=0x40 => char::from_u32(code),
        0xA3 => Some('≤'),
        0xA5 => Some('∞'),
        0xAC => Some('←'),
        0xAD => Some('↑'),
        0xAE => Some('→'),
        0xAF => Some('↓'),
        0xB0 => Some('°'),
        0xB1 => Some('±'),
        0xB3 => Some('≥'),
        0xB4 => Some('×'),
        0xB6 => Some('∂'),
        0xB7 => Some('•'),
        0xB8 => Some('÷'),
        0xB9 => Some('≠'),
        0xBA => Some('≡'),
        0xBB => Some('≈'),
        0xBC => Some('…'),
        0xC5 => Some('⊕'),
        0xC6 => Some('∅'),
        0xC7 => Some('∩'),
        0xC8 => Some('∪'),
        0xCE => Some('∈'),
        0xD0 => Some('∠'),
        0xD1 => Some('∇'),
        0xD6 => Some('√'),
        0xD7 => Some('⋅'),
        0xDB => Some('⇔'),
        0xDE => Some('⇒'),
        0xE5 => Some('∑'),
        0xF2 => Some('∫'),
        _ => None,
    }
}

static CAPTION_PREFIX: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^\s*(?:figure|fig\.?|table|tab\.?|abbildung|abb\.?|tabelle|图|表|рисунок|рис\.|таблица)(?:~|\s)*[0-9]+(?:[.\-][0-9]+)*\s*(?::|\.|---|--|：|-)?\s*").unwrap()
});

static TABLE_WORD: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^\s*(?:table|tab\.|tabelle|表|таблица)").unwrap());
static FIGURE_WORD: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^\s*(?:figure|fig\.|abbildung|abb\.|图|рис)").unwrap());

fn strip_caption_prefix(s: &str) -> String {
    let t = CAPTION_PREFIX.replace(s, "").to_string();
    if t.len() < s.len() {
        return if t.trim().is_empty() { s.trim().to_string() } else { t.trim().to_string() };
    }
    let trimmed = s.trim_start();
    for cmd in ["\\textbf{", "\\textit{", "\\textsc{", "\\uline{", "\\texttt{"] {
        if let Some(rest) = trimmed.strip_prefix(cmd) {
            if let Some(close) = find_matching_brace(rest) {
                let inner = &rest[..close];
                let after = &rest[close + 1..];
                if CAPTION_PREFIX.is_match(inner) {
                    let inner_stripped = CAPTION_PREFIX.replace(inner, "");
                    let mut rebuilt = String::new();
                    if !inner_stripped.trim().is_empty() {
                        rebuilt.push_str(cmd);
                        rebuilt.push_str(inner_stripped.trim_start());
                        rebuilt.push('}');
                    }
                    rebuilt.push_str(after);
                    let res = rebuilt.trim();
                    if !res.is_empty() {
                        return res.to_string();
                    }
                }
            }
        }
    }
    s.trim().to_string()
}

fn find_matching_brace(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 1i32;
    let mut i = 0;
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

fn fmt_frac(f: f64) -> String {
    let s = format!("{:.2}", f);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s.is_empty() {
        "0".into()
    } else {
        s
    }
}

// ---------------------------------------------------------------------------------------------
// Converter
// ---------------------------------------------------------------------------------------------

struct Conv<'a> {
    pkg: Package,
    rels: Rc<HashMap<String, Rel>>,
    footnote_rels: Rc<HashMap<String, Rel>>,
    footnote_dir: String,
    endnote_rels: Rc<HashMap<String, Rel>>,
    endnote_dir: String,
    doc_dir: String,
    styles: Styles,
    numbering: Numbering,
    footnotes: HashMap<String, Node<'a, 'a>>,
    endnotes: HashMap<String, Node<'a, 'a>>,
    out_dir: PathBuf,
    media_dir: String,
    images: Vec<String>,
    media_written: HashMap<String, String>,
    used_names: HashSet<String>,
    warnings: Vec<String>,
    warnings_seen: HashSet<String>,
    math: bool,
    enumitem: bool,
    text_width_emu: f64,
    fields: Vec<Field>,
    field_instrs: usize,
    field_tocs: usize,
    field_links: usize,
    serial: u64,
    in_table: u32,
    table_notes: Vec<String>,
    pending: Vec<Block>,
    toc_done: bool,
    headings_numbered: bool,
    raw_mode: bool,
    in_link: bool,
    depth: u32,
    inline_depth: u32,
    cell_counts: HashMap<(String, u32), u32>,
}

impl<'a> Conv<'a> {
    fn warn(&mut self, msg: impl Into<String>) {
        if self.warnings.len() >= MAX_WARNINGS {
            return;
        }
        let msg = msg.into();
        if self.warnings_seen.insert(msg.clone()) {
            self.warnings.push(msg);
        }
    }

    fn new_buf(&mut self) -> Buf {
        self.serial += 1;
        Buf { items: vec![], serial: self.serial, last_char: ' ' }
    }

    fn suppressed(&self) -> bool {
        self.field_instrs > 0 || self.field_tocs > 0
    }

    fn is_in_link(&self) -> bool {
        self.in_link || self.field_links > 0
    }

    // ----- block level ------------------------------------------------------------------------

    fn convert_blocks<'x>(&mut self, n: Node<'x, 'x>, out: &mut Vec<Block>) {
        if self.depth > 40 {
            self.warn("The document nesting is too deep; some content was skipped.");
            return;
        }
        self.depth += 1;
        for c in elements(n) {
            if local(c) == "AlternateContent" {
                if let Some(ch) = choose_alternate(c) {
                    self.convert_blocks(ch, out);
                }
                continue;
            }
            if is_m(c, "oMathPara") {
                let s = omml2tex::omath_para_to_latex_seen(c, &mut self.warnings, &mut self.warnings_seen);
                if !s.is_empty() {
                    self.math = true;
                    out.push(Block::Raw(s));
                }
                continue;
            }
            if !is_w_ns(c) {
                continue;
            }
            match local(c) {
                "p" => self.convert_paragraph(c, out),
                "tbl" => {
                    if let Some(t) = self.convert_table(c) {
                        out.push(Block::Table(t));
                    }
                }
                "sdt" => {
                    let is_toc = wchild(c, "sdtPr")
                        .map(|pr| {
                            pr.descendants()
                                .filter(|d| is_w(*d, "docPartGallery"))
                                .any(|d| attr(d, "val").map(|v| v.to_ascii_lowercase().contains("table of contents")).unwrap_or(false))
                        })
                        .unwrap_or(false);
                    if is_toc && !self.suppressed() {
                        if !self.toc_done {
                            self.toc_done = true;
                            out.push(Block::Raw("\\tableofcontents".into()));
                        }
                    } else if let Some(sc) = wchild(c, "sdtContent") {
                        self.convert_blocks(sc, out);
                    }
                }
                "customXml" | "ins" | "moveTo" | "sdtContent" => self.convert_blocks(c, out),
                "del" | "moveFrom" => self.warn_tracked(),
                "altChunk" => self.warn("An embedded document part (altChunk) was not converted."),
                "sectPr" => self.section_props(c, true, out),
                _ => {}
            }
        }
        self.depth -= 1;
    }

    fn warn_tracked(&mut self) {
        self.warn("The document contains tracked changes: insertions were kept and deletions removed (changes accepted).");
    }

    fn section_props(&mut self, s: Node, last: bool, out: &mut Vec<Block>) {
        if s.children().any(|c| is_w(c, "headerReference") || is_w(c, "footerReference")) {
            self.warn("Headers and footers were not converted.");
        }
        if let Some(cols) = wchild(s, "cols") {
            if attr(cols, "num").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1) > 1 {
                self.warn("Multi-column page layout was not converted (single column is used).");
            }
        }
        if !last {
            let t = wval(s, "type").unwrap_or("nextPage");
            if matches!(t, "nextPage" | "oddPage" | "evenPage") {
                out.push(Block::Raw("\\clearpage".into()));
            }
        }
    }

    /// Scan a skipped paragraph only for field state (`fldChar`, `instrText`, `fldSimple`) so
    /// multi-paragraph fields stay balanced without extracting media or emitting content.
    fn scan_fields_only<'x>(&mut self, n: Node<'x, 'x>, buf: &mut Buf) {
        if self.inline_depth >= MAX_INLINE_DEPTH {
            return;
        }
        self.inline_depth += 1;
        for c in elements(n) {
            if local(c) == "AlternateContent" {
                if let Some(ch) = choose_alternate(c) {
                    self.scan_fields_only(ch, buf);
                }
                continue;
            }
            if !is_w_ns(c) {
                continue;
            }
            match local(c) {
                "r" => self.scan_run_fields(c, buf, 0),
                "fldSimple" => {
                    if matches!(classify_field(attr(c, "instr").unwrap_or("")), FKind::Toc) && !self.toc_done && !self.suppressed() {
                        self.toc_done = true;
                        self.pending.push(Block::Raw("\\tableofcontents".into()));
                    }
                    self.scan_fields_only(c, buf);
                }
                "hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml" | "dir" | "bdo" => {
                    self.scan_fields_only(c, buf);
                }
                "sdt" => {
                    if let Some(sc) = wchild(c, "sdtContent") {
                        self.scan_fields_only(sc, buf);
                    }
                }
                _ => {}
            }
        }
        self.inline_depth -= 1;
    }

    fn scan_run_fields<'x>(&mut self, n: Node<'x, 'x>, buf: &mut Buf, depth: u32) {
        if depth >= MAX_INLINE_DEPTH {
            return;
        }
        for c in elements(n) {
            if local(c) == "AlternateContent" {
                if let Some(ch) = choose_alternate(c) {
                    self.scan_run_fields(ch, buf, depth + 1);
                }
                continue;
            }
            if !is_w_ns(c) {
                continue;
            }
            match local(c) {
                "fldChar" => self.fld_char(c, buf),
                "instrText" => {
                    if let Some(f) = self.fields.last_mut() {
                        if f.phase == Phase::Instr {
                            f.instr.push_str(c.text().unwrap_or(""));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn convert_paragraph<'x>(&mut self, p: Node<'x, 'x>, out: &mut Vec<Block>) {
        let ppr = wchild(p, "pPr");
        let style_id: Option<String> = ppr
            .and_then(|pp| wval(pp, "pStyle"))
            .map(str::to_string)
            .or_else(|| self.styles.default_para.clone());
        let sid = style_id.as_deref().unwrap_or("");
        let mut kind = if style_id.is_some() { self.styles.kind(sid) } else { PKind::Normal };
        if kind == PKind::Normal || kind == PKind::ListPara {
            if let Some(l) = ppr.and_then(|pp| wval(pp, "outlineLvl")).and_then(|v| v.parse::<u32>().ok()) {
                if l < 9 {
                    kind = PKind::Heading(l as u8 + 1);
                }
            }
        }
        if kind == PKind::Skip {
            let mut buf = self.new_buf();
            self.scan_fields_only(p, &mut buf);
            out.append(&mut self.pending);
            if let Some(s) = ppr.and_then(|pp| wchild(pp, "sectPr")) {
                self.section_props(s, false, out);
            }
            return;
        }
        if kind == PKind::TocEntry {
            // TOC entries outside a TOC field: replace the whole TOC by \tableofcontents.
            if !self.toc_done && !self.suppressed() {
                self.toc_done = true;
                out.push(Block::Raw("\\tableofcontents".into()));
            }
            // still process fields so the field stack stays balanced
            let mut buf = self.new_buf();
            self.scan_fields_only(p, &mut buf);
            out.append(&mut self.pending);
            if let Some(s) = ppr.and_then(|pp| wchild(pp, "sectPr")) {
                self.section_props(s, false, out);
            }
            return;
        }

        // numbering
        let (mut num_id, mut ilvl) = if style_id.is_some() { self.styles.num(sid) } else { (None, None) };
        if let Some(np) = ppr.and_then(|pp| wchild(pp, "numPr")) {
            if let Some(n) = wval(np, "numId") {
                num_id = Some(n.to_string());
            }
            if let Some(l) = wval(np, "ilvl").and_then(|v| v.parse::<u32>().ok()) {
                ilvl = Some(l.min(MAX_ILVL));
            }
        }
        let mut list = None;
        if let Some(n) = num_id.filter(|n| n != "0") {
            let il = ilvl.unwrap_or(0).min(MAX_ILVL);
            if let Some(l) = self.numbering.lvl(&self.styles, &n, il) {
                if l.fmt != "none" {
                    if matches!(kind, PKind::Heading(_)) {
                        self.headings_numbered = true;
                    } else if matches!(kind, PKind::Normal | PKind::ListPara) {
                        list = Some((n, il));
                    }
                }
            }
        }
        let indented = ppr
            .and_then(|pp| wchild(pp, "ind"))
            .and_then(|ind| attr(ind, "left").or(attr(ind, "start")))
            .and_then(|v| v.parse::<i64>().ok())
            .map(|v| v > 0)
            .unwrap_or(false);
        let cont = list.is_none() && (kind == PKind::ListPara || (kind == PKind::Normal && indented));

        let jc = ppr.and_then(|pp| wval(pp, "jc")).map(str::to_string).or_else(|| style_id.as_deref().and_then(|s| self.styles.jc(s)));
        let align = match jc.as_deref() {
            Some("center") => Align::Center,
            Some("right") | Some("end") => Align::Right,
            _ => Align::Left,
        };

        if ppr.and_then(|pp| on_off(wchild(pp, "pageBreakBefore"))).unwrap_or(false) {
            out.push(Block::Raw("\\newpage".into()));
        }

        let structural = matches!(
            kind,
            PKind::Heading(_) | PKind::Title | PKind::Subtitle | PKind::Caption(_) | PKind::Quote | PKind::Author | PKind::Date
        );
        let pc = PCtx {
            para_rpr: style_id.as_deref().map(|s| self.styles.rpr(s)).unwrap_or_default(),
            use_para_rpr: !structural,
            no_bold: matches!(kind, PKind::Heading(_) | PKind::Title | PKind::Subtitle),
        };

        let mut buf = self.new_buf();
        let was_raw = self.raw_mode;
        self.raw_mode = kind == PKind::Code && self.in_table == 0;
        self.walk(p, &mut buf, &pc);
        self.raw_mode = was_raw;
        let pending = std::mem::take(&mut self.pending);

        if kind == PKind::Code && self.in_table == 0 {
            let text = render_raw(&buf.items);
            if !text.trim().is_empty() {
                out.push(Block::Code(text));
            }
        } else {
            // split at page breaks
            let mut seg: Vec<Inl> = vec![];
            let mut first = true;
            let mut segments: Vec<Option<Vec<Inl>>> = vec![];
            for it in buf.items {
                if let Inl::PageBreak = it {
                    segments.push(Some(std::mem::take(&mut seg)));
                    segments.push(None);
                } else {
                    seg.push(it);
                }
            }
            segments.push(Some(seg));
            for s in segments {
                match s {
                    None => out.push(Block::Raw("\\newpage".into())),
                    Some(items) => {
                        if items_is_empty(&items) {
                            continue;
                        }
                        out.push(Block::Para(Para {
                            kind,
                            items,
                            align,
                            list: if first { list.clone() } else { None },
                            cont: cont || !first && list.is_some(),
                            caption: None,
                        }));
                        first = false;
                    }
                }
            }
        }
        out.extend(pending);
        if let Some(s) = ppr.and_then(|pp| wchild(pp, "sectPr")) {
            self.section_props(s, false, out);
        }
    }

    // ----- inline level -----------------------------------------------------------------------

    fn walk<'x>(&mut self, n: Node<'x, 'x>, buf: &mut Buf, pc: &PCtx) {
        if self.inline_depth >= MAX_INLINE_DEPTH {
            self.warn("The document nesting is too deep; some content was skipped.");
            return;
        }
        self.inline_depth += 1;
        for c in elements(n) {
            self.inline(c, buf, pc);
        }
        self.inline_depth -= 1;
    }

    fn inline<'x>(&mut self, c: Node<'x, 'x>, buf: &mut Buf, pc: &PCtx) {
        if is_m(c, "oMathPara") {
            if self.suppressed() {
                return;
            }
            let s = omml2tex::omath_para_to_latex_seen(c, &mut self.warnings, &mut self.warnings_seen);
            if !s.is_empty() {
                self.math = true;
                if self.raw_mode {
                    buf.items.push(Inl::Txt(Fmt::default(), s));
                } else {
                    buf.items.push(Inl::Display(s));
                }
                buf.last_char = ' ';
            }
            return;
        }
        if is_m(c, "oMath") {
            if self.suppressed() {
                return;
            }
            let s = omml2tex::omath_to_latex_seen(c, &mut self.warnings, &mut self.warnings_seen);
            if !s.is_empty() {
                self.math = true;
                buf.items.push(Inl::Txt(Fmt::default(), format!("${s}$")));
                buf.last_char = 'x';
            }
            return;
        }
        if local(c) == "AlternateContent" {
            if let Some(ch) = choose_alternate(c) {
                self.walk(ch, buf, pc);
            }
            return;
        }
        if !is_w_ns(c) {
            return;
        }
        match local(c) {
            "r" => self.run(c, buf, pc),
            "hyperlink" => self.hyperlink(c, buf, pc),
            "fldSimple" => self.fld_simple(c, buf, pc),
            "ins" | "moveTo" => {
                self.warn_tracked();
                self.walk(c, buf, pc)
            }
            "smartTag" | "customXml" | "dir" | "bdo" => self.walk(c, buf, pc),
            "sdt" => {
                if let Some(sc) = wchild(c, "sdtContent") {
                    self.walk(sc, buf, pc)
                }
            }
            "del" | "moveFrom" => self.warn_tracked(),
            _ => {}
        }
    }

    fn run_fmt(&self, r: Node, pc: &PCtx) -> (Fmt, bool) {
        let rpr = wchild(r, "rPr");
        let mut eff = rpr.map(parse_rpr).unwrap_or_default();
        let mut link_style = false;
        let mut code_style = false;
        if let Some(id) = rpr.and_then(|p| wval(p, "rStyle")) {
            eff = eff.or(self.styles.rpr(id));
            link_style = self.styles.is_link_style(id);
            code_style = self.styles.is_code_style(id);
        }
        if pc.use_para_rpr {
            eff = eff.or(pc.para_rpr);
        }
        eff = eff.or(self.styles.doc_rpr);
        let sup = eff.sup == Some(true);
        (
            Fmt {
                b: eff.b == Some(true) && !pc.no_bold,
                i: eff.i == Some(true),
                u: eff.u == Some(true) && !link_style && !self.is_in_link(),
                s: eff.strike == Some(true),
                sup,
                sub: !sup && eff.sub == Some(true),
                sc: eff.sc == Some(true),
                tt: eff.mono == Some(true) || code_style,
            },
            eff.vanish == Some(true),
        )
    }

    fn push_text(&mut self, buf: &mut Buf, fmt: Fmt, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.raw_mode {
            buf.items.push(Inl::Txt(Fmt::default(), text.to_string()));
            if let Some(c) = text.chars().last() {
                buf.last_char = c;
            }
            return;
        }
        let mut out = String::new();
        if escape_text_into(text, &mut out, &mut buf.last_char) {
            self.math = true;
        }
        if !out.is_empty() {
            buf.items.push(Inl::Txt(fmt, out));
        }
    }

    fn run<'x>(&mut self, r: Node<'x, 'x>, buf: &mut Buf, pc: &PCtx) {
        let (fmt, hidden) = self.run_fmt(r, pc);
        self.run_elements(r, fmt, hidden, buf, 0);
    }

    fn run_elements<'x>(&mut self, n: Node<'x, 'x>, fmt: Fmt, hidden: bool, buf: &mut Buf, depth: u32) {
        if depth >= MAX_INLINE_DEPTH {
            self.warn("The document nesting is too deep; some content was skipped.");
            return;
        }
        for c in elements(n) {
            if local(c) == "AlternateContent" {
                if let Some(ch) = choose_alternate(c) {
                    self.run_elements(ch, fmt, hidden, buf, depth + 1);
                }
            } else {
                self.run_child(c, fmt, hidden, buf);
            }
        }
    }

    fn run_child<'x>(&mut self, c: Node<'x, 'x>, fmt: Fmt, hidden: bool, buf: &mut Buf) {
        if !is_w_ns(c) {
            if local(c) == "oMath" && is_m_ns(c) && !hidden && !self.suppressed() {
                let s = omml2tex::omath_to_latex_seen(c, &mut self.warnings, &mut self.warnings_seen);
                if !s.is_empty() {
                    self.math = true;
                    buf.items.push(Inl::Txt(Fmt::default(), format!("${s}$")));
                    buf.last_char = 'x';
                }
            }
            return;
        }
        match local(c) {
            "fldChar" => {
                self.fld_char(c, buf);
                return;
            }
            "instrText" => {
                if let Some(f) = self.fields.last_mut() {
                    if f.phase == Phase::Instr {
                        f.instr.push_str(c.text().unwrap_or(""));
                    }
                }
                return;
            }
            _ => {}
        }
        if self.suppressed() || hidden {
            return;
        }
        match local(c) {
            "t" => {
                let t = c.text().unwrap_or("");
                self.push_text(buf, fmt, t);
            }
            "tab" | "ptab" => {
                if self.raw_mode {
                    buf.items.push(Inl::Txt(Fmt::default(), "\t".into()));
                } else {
                    buf.items.push(Inl::Txt(fmt, "\\quad{} ".into()));
                }
                buf.last_char = ' ';
            }
            "br" => {
                match attr(c, "type") {
                    Some("page") => buf.items.push(if self.in_table > 0 || self.raw_mode { Inl::Break } else { Inl::PageBreak }),
                    Some("column") => buf.items.push(Inl::Txt(fmt, " ".into())),
                    _ => buf.items.push(Inl::Break),
                }
                buf.last_char = ' ';
            }
            "cr" => {
                buf.items.push(Inl::Break);
                buf.last_char = ' ';
            }
            "noBreakHyphen" => self.push_text(buf, fmt, "-"),
            "softHyphen" => {
                if !self.raw_mode {
                    buf.items.push(Inl::Txt(fmt, "\\-".into()));
                }
            }
            "sym" => {
                let font = attr(c, "font").unwrap_or("").to_ascii_lowercase();
                let code = attr(c, "char").and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0);
                let ch = if font.contains("symbol") {
                    symbol_font_char(code)
                } else if code < 0xF000 {
                    char::from_u32(code)
                } else {
                    None
                };
                match ch {
                    Some(ch) => self.push_text(buf, fmt, &ch.to_string()),
                    None => self.warn(format!("Symbol characters from the font \"{}\" were not converted.", attr(c, "font").unwrap_or("?"))),
                }
            }
            "footnoteReference" | "endnoteReference" => {
                if let Some(id) = attr(c, "id") {
                    let end = local(c) == "endnoteReference";
                    if end {
                        self.warn("Endnotes were converted to footnotes.");
                    }
                    self.note(id, end, buf);
                }
            }
            "drawing" => self.drawing(c, buf),
            "pict" => self.vml(c, buf, false),
            "object" => self.vml(c, buf, true),
            "commentReference" => self.warn("Comments were not imported."),
            _ => {}
        }
    }

    fn note(&mut self, id: &str, end: bool, buf: &mut Buf) {
        let node = if end { self.endnotes.get(id).copied() } else { self.footnotes.get(id).copied() };
        let Some(node) = node else {
            self.warn("A footnote reference points to a missing footnote.");
            return;
        };
        if self.depth > 30 {
            return;
        }
        let saved_fields = std::mem::take(&mut self.fields);
        let saved_instrs = std::mem::replace(&mut self.field_instrs, 0);
        let saved_tocs = std::mem::replace(&mut self.field_tocs, 0);
        let saved_flinks = std::mem::replace(&mut self.field_links, 0);
        let saved_table = std::mem::replace(&mut self.in_table, 0);
        let saved_raw = std::mem::replace(&mut self.raw_mode, false);
        let saved_link = std::mem::replace(&mut self.in_link, false);
        let saved_pending = std::mem::take(&mut self.pending);
        let note_rels = if end { Rc::clone(&self.endnote_rels) } else { Rc::clone(&self.footnote_rels) };
        let note_dir = if end { self.endnote_dir.clone() } else { self.footnote_dir.clone() };
        let saved_rels = std::mem::replace(&mut self.rels, note_rels);
        let saved_dir = std::mem::replace(&mut self.doc_dir, note_dir);
        let mut blocks = vec![];
        self.convert_blocks(node, &mut blocks);
        self.rels = saved_rels;
        self.doc_dir = saved_dir;
        self.fields = saved_fields;
        self.field_instrs = saved_instrs;
        self.field_tocs = saved_tocs;
        self.field_links = saved_flinks;
        self.in_table = saved_table;
        self.raw_mode = saved_raw;
        self.in_link = saved_link;
        self.pending = saved_pending;
        let text = self.simple_render(&blocks, Mode::default()).join("\n\n");
        let text = text.trim().to_string();
        if self.in_table > 0 {
            buf.items.push(Inl::Txt(Fmt::default(), "\\footnotemark{}".into()));
            self.table_notes.push(text);
        } else {
            buf.items.push(Inl::Note(text));
        }
        buf.last_char = 'x';
    }

    fn hyperlink<'x>(&mut self, h: Node<'x, 'x>, buf: &mut Buf, pc: &PCtx) {
        let url = attr(h, "id")
            .and_then(|id| self.rels.get(id))
            .filter(|r| r.external)
            .map(|r| r.target.clone())
            .map(|u| match attr(h, "anchor") {
                Some(a) if !a.is_empty() => format!("{u}#{a}"),
                _ => u,
            })
            .filter(|u| is_safe_url(u));
        if self.raw_mode || self.is_in_link() || url.is_none() {
            self.walk(h, buf, pc);
            return;
        }
        let mut sub = self.new_buf();
        let saved = std::mem::replace(&mut self.in_link, true);
        self.walk(h, &mut sub, pc);
        self.in_link = saved;
        self.push_link(buf, &url.unwrap_or_default(), sub.items);
    }

    fn push_link(&mut self, buf: &mut Buf, url: &str, items: Vec<Inl>) {
        if self.is_in_link() || !is_safe_url(url) {
            buf.items.extend(items);
            return;
        }
        let mode = Mode { table: self.in_table > 0, no_notes: true, single_line: true, ..Default::default() };
        let inner = render_items(&items, mode);
        if inner.trim().is_empty() {
            return;
        }
        let escaped = escape_url(url);
        if escaped.is_empty() {
            buf.items.extend(items);
            return;
        }
        buf.items.push(Inl::Txt(Fmt::default(), format!("\\href{{{escaped}}}{{{}}}", inner.trim())));
        buf.last_char = 'x';
    }

    fn fld_simple<'x>(&mut self, f: Node<'x, 'x>, buf: &mut Buf, pc: &PCtx) {
        match classify_field(attr(f, "instr").unwrap_or("")) {
            FKind::Toc => {
                if !self.toc_done && !self.suppressed() {
                    self.toc_done = true;
                    self.pending.push(Block::Raw("\\tableofcontents".into()));
                }
            }
            FKind::Link(url) if !self.raw_mode && !self.is_in_link() && is_safe_url(&url) => {
                let mut sub = self.new_buf();
                let saved = std::mem::replace(&mut self.in_link, true);
                self.walk(f, &mut sub, pc);
                self.in_link = saved;
                self.push_link(buf, &url, sub.items);
            }
            _ => self.walk(f, buf, pc),
        }
    }

    fn fld_char(&mut self, c: Node, buf: &mut Buf) {
        match attr(c, "fldCharType") {
            Some("begin") => {
                self.fields.push(Field {
                    instr: String::new(),
                    phase: Phase::Instr,
                    kind: FKind::Plain,
                    serial: buf.serial,
                    start: 0,
                    counted_link: false,
                });
                self.field_instrs += 1;
            }
            Some("separate") => {
                if let Some(f) = self.fields.last_mut() {
                    if f.phase == Phase::Instr {
                        self.field_instrs = self.field_instrs.saturating_sub(1);
                        let outer_suppressed = self.field_instrs > 0 || self.field_tocs > 0;
                        f.phase = Phase::Result;
                        f.kind = classify_field(&f.instr);
                        f.serial = buf.serial;
                        f.start = buf.items.len();
                        match &f.kind {
                            FKind::Toc => {
                                self.field_tocs += 1;
                                if !self.toc_done && !outer_suppressed {
                                    self.toc_done = true;
                                    self.pending.push(Block::Raw("\\tableofcontents".into()));
                                }
                            }
                            FKind::Link(u) if !outer_suppressed && is_safe_url(u) => {
                                self.field_links += 1;
                                f.counted_link = true;
                            }
                            _ => {}
                        }
                    }
                }
            }
            Some("end") => {
                if let Some(f) = self.fields.pop() {
                    if f.phase == Phase::Instr {
                        self.field_instrs = self.field_instrs.saturating_sub(1);
                        if matches!(classify_field(&f.instr), FKind::Toc) && !self.toc_done && !self.suppressed() {
                            self.toc_done = true;
                            self.pending.push(Block::Raw("\\tableofcontents".into()));
                        }
                    } else {
                        if matches!(f.kind, FKind::Toc) {
                            self.field_tocs = self.field_tocs.saturating_sub(1);
                        }
                        if f.counted_link {
                            self.field_links = self.field_links.saturating_sub(1);
                        }
                        if let FKind::Link(url) = f.kind {
                            if f.serial == buf.serial && f.start <= buf.items.len() && !self.raw_mode && !self.suppressed() {
                                let items: Vec<Inl> = buf.items.drain(f.start..).collect();
                                self.push_link(buf, &url, items);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // ----- images and drawings ----------------------------------------------------------------

    fn drawing<'x>(&mut self, d: Node<'x, 'x>, buf: &mut Buf) {
        let Some(container) = elements(d).find(|c| matches!(local(*c), "inline" | "anchor")) else { return };
        let anchored = local(container) == "anchor";
        let extent = child_local(container, "extent").and_then(|e| attr(e, "cx")).and_then(|v| v.parse::<f64>().ok());
        let mut uri: &str = "";
        let mut blips: Vec<Node<'x, 'x>> = vec![];
        let mut textboxes: Vec<Node<'x, 'x>> = vec![];
        walk_alt_aware(d, true, 0, &mut |n| match local(n) {
            "graphicData" if uri.is_empty() => {
                if let Some(u) = attr(n, "uri") {
                    uri = u;
                }
            }
            "blip" => blips.push(n),
            "txbxContent" => textboxes.push(n),
            _ => {}
        });
        if uri.contains("/chart") || uri.contains("chartex") {
            self.warn("Charts were not converted.");
            return;
        }
        if uri.contains("/diagram") {
            self.warn("SmartArt diagrams were not converted.");
            return;
        }
        let mut imgs = vec![];
        for b in &blips {
            let cx = if blips.len() == 1 {
                extent
            } else {
                let mut pic_cx = None;
                if let Some(pic) = b.ancestors().find(|a| local(*a) == "pic") {
                    walk_alt_aware(pic, true, 0, &mut |n| {
                        if pic_cx.is_none() && local(n) == "ext" {
                            pic_cx = attr(n, "cx").and_then(|v| v.parse::<f64>().ok());
                        }
                    });
                }
                pic_cx
            };
            if let Some(rid) = attr(*b, "embed") {
                if let Some(l) = self.image_latex(rid, cx) {
                    imgs.push(l);
                }
            } else if attr(*b, "link").is_some() {
                self.warn("Linked (not embedded) images were not imported.");
            }
        }
        let has_textbox = !textboxes.is_empty();
        for tb in textboxes {
            self.warn("Text boxes were converted to ordinary paragraphs placed after their anchor paragraph.");
            let mut blocks = vec![];
            let saved_pending = std::mem::take(&mut self.pending);
            self.convert_blocks(tb, &mut blocks);
            let nested_pending = std::mem::replace(&mut self.pending, saved_pending);
            self.pending.extend(blocks);
            self.pending.extend(nested_pending);
        }
        if blips.is_empty() && !has_textbox {
            self.warn("Drawn shapes (lines, arrows, shapes drawn in Word) were not converted; re-create them in LaTeX if they matter.");
        }
        for l in imgs {
            if anchored && self.in_table == 0 {
                self.pending.push(Block::Para(Para {
                    kind: PKind::Normal,
                    items: vec![Inl::Image(l)],
                    align: Align::Center,
                    list: None,
                    cont: false,
                    caption: None,
                }));
            } else {
                buf.items.push(Inl::Image(l));
                buf.last_char = 'x';
            }
        }
    }

    fn vml<'x>(&mut self, n: Node<'x, 'x>, buf: &mut Buf, object: bool) {
        let mut ole_prog: Option<&str> = None;
        let mut imagedatas: Vec<Node<'x, 'x>> = vec![];
        let mut textboxes: Vec<Node<'x, 'x>> = vec![];
        walk_alt_aware(n, true, 0, &mut |d| match local(d) {
            "OLEObject" if ole_prog.is_none() => ole_prog = attr(d, "ProgID"),
            "imagedata" => imagedatas.push(d),
            "txbxContent" => textboxes.push(d),
            _ => {}
        });
        if object {
            let prog = ole_prog.unwrap_or("");
            if prog.starts_with("Equation") {
                self.warn("Equations from the old Equation Editor 3.0 were imported as images.");
            } else {
                self.warn("Embedded objects (OLE) were imported as their preview image.");
            }
        }
        let mut found = false;
        for im in imagedatas {
            let rid = im
                .attributes()
                .find(|a| a.name() == "id" && a.namespace().map(|ns| ns.contains("relationships")).unwrap_or(false))
                .map(|a| a.value())
                .or(attr(im, "relid"));
            let Some(rid) = rid else { continue };
            let width = im
                .ancestors()
                .find(|a| matches!(local(*a), "shape" | "rect"))
                .and_then(|s| attr(s, "style"))
                .and_then(vml_width_emu);
            if let Some(l) = self.image_latex(rid, width) {
                buf.items.push(Inl::Image(l));
                buf.last_char = 'x';
                found = true;
            }
        }
        for tb in textboxes {
            found = true;
            self.warn("Text boxes were converted to ordinary paragraphs placed after their anchor paragraph.");
            let mut blocks = vec![];
            let saved_pending = std::mem::take(&mut self.pending);
            self.convert_blocks(tb, &mut blocks);
            let nested_pending = std::mem::replace(&mut self.pending, saved_pending);
            self.pending.extend(blocks);
            self.pending.extend(nested_pending);
        }
        if !found && !object {
            self.warn("Drawn shapes (lines, arrows, shapes drawn in Word) were not converted; re-create them in LaTeX if they matter.");
        }
    }

    fn image_latex(&mut self, rid: &str, cx: Option<f64>) -> Option<String> {
        let rel = self.rels.get(rid)?.clone();
        if rel.external {
            self.warn("Linked (not embedded) images were not imported.");
            return None;
        }
        if !rel.rtype.ends_with("/image") {
            self.warn(format!("Skipped non-image media reference ({}).", rel.target));
            return None;
        }
        let part = resolve_part(&self.doc_dir, &rel.target);
        let rel_path = match self.media_written.get(&part) {
            Some(p) => p.clone(),
            None => {
                if self.images.len() >= MAX_IMAGES {
                    self.warn(format!("The document contains more than {MAX_IMAGES} images; extra images were skipped."));
                    return None;
                }
                let base = part.rsplit('/').next().unwrap_or("");
                let sanitized: String = base
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
                    .collect();
                let sanitized = sanitized.trim_end_matches(['.', ' ']);
                let (raw_stem, raw_ext) = if let Some(rest) = sanitized.strip_prefix('.') {
                    let rest = rest.trim_start_matches('.');
                    match rest.rfind('.') {
                        Some(i) => (&rest[..i], &rest[i + 1..]),
                        None => ("", rest),
                    }
                } else {
                    match sanitized.rfind('.') {
                        Some(i) => (&sanitized[..i], &sanitized[i + 1..]),
                        None => (sanitized, ""),
                    }
                };
                let ext_lower = raw_ext.to_ascii_lowercase();
                if !EXTRACTABLE_IMAGE_EXTS.contains(&ext_lower.as_str()) {
                    self.warn(format!("Skipped non-image or unsupported media file \"{}\".", rel.target));
                    return None;
                }
                let mut stem = raw_stem.trim_matches(['.', ' ']).to_string();
                if stem.len() > 64 {
                    stem.truncate(64);
                    stem = stem.trim_end_matches(['.', ' ']).to_string();
                }
                if stem.is_empty() {
                    stem = format!("image{}", self.images.len() + 1);
                } else if is_windows_reserved_stem(&stem) {
                    stem = format!("img_{stem}");
                }
                let mut name = format!("{stem}.{raw_ext}");
                let mut k = 1usize;
                while self.used_names.contains(&name.to_ascii_lowercase()) {
                    k += 1;
                    name = format!("{stem}-{k}.{raw_ext}");
                }
                let Some(bytes) = self.pkg.read_media(&part) else {
                    self.warn(format!("The image {} is missing or too large to extract.", rel.target));
                    return None;
                };
                self.used_names.insert(name.to_ascii_lowercase());
                let dir = if self.media_dir.is_empty() { self.out_dir.clone() } else { self.out_dir.join(&self.media_dir) };
                if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(&name), &bytes)) {
                    self.warn(format!("Could not write image {name}: {e}"));
                    return None;
                }
                let rel_path = if self.media_dir.is_empty() { name.clone() } else { format!("{}/{}", self.media_dir, name) };
                self.images.push(rel_path.clone());
                self.media_written.insert(part.clone(), rel_path.clone());
                rel_path
            }
        };
        let ext = Path::new(&rel_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "pdf" | "eps") {
            self.warn(format!(
                "Some images use a format LaTeX cannot include ({}); they were extracted but replaced by a placeholder. Convert them to PNG or PDF.",
                ext.to_ascii_uppercase()
            ));
            return Some(format!("\\fbox{{\\texttt{{{}}}}}", escape_text(&rel_path)));
        }
        let width = match cx {
            Some(cx) if cx.is_finite() && cx > 0.0 => {
                let f = cx / self.text_width_emu;
                if f >= 0.995 {
                    "width=\\linewidth".to_string()
                } else {
                    format!("width={}\\linewidth", fmt_frac(f.max(0.05)))
                }
            }
            _ => "width=0.5\\linewidth".to_string(),
        };
        Some(format!("\\includegraphics[{width}]{{{rel_path}}}"))
    }

    // ----- tables -----------------------------------------------------------------------------

    fn convert_table<'x>(&mut self, tbl: Node<'x, 'x>) -> Option<TableBlock> {
        if self.depth > 30 {
            return None;
        }
        self.in_table += 1;
        self.depth += 1;
        let grid: Vec<f64> = wchild(tbl, "tblGrid")
            .map(|g| {
                g.children()
                    .filter(|c| is_w(*c, "gridCol"))
                    .take(MAX_TABLE_COLS)
                    .map(|c| {
                        attr(c, "w")
                            .and_then(|v| v.parse::<f64>().ok())
                            .filter(|w| w.is_finite() && *w > 0.0)
                            .unwrap_or(0.0)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let look_first_row = wchild(tbl, "tblPr").and_then(|p| wchild(p, "tblLook")).map(|l| {
            attr(l, "firstRow") == Some("1")
                || attr(l, "firstRow") == Some("true")
                || attr(l, "val").and_then(|v| u32::from_str_radix(v, 16).ok()).map(|v| v & 0x20 != 0).unwrap_or(false)
        });

        struct Cell {
            col: usize,
            span: usize,
            vm: u8, // 0 none, 1 restart, 2 continue
            text: String,
            needs_p: bool,
            rowspan: usize,
            align: Align,
        }
        let mut rows: Vec<Vec<Cell>> = vec![];
        let mut header_rows = 0usize;
        let mut header_done = false;
        let mut row_ends = vec![];
        let mut truncated_cols = false;
        for tr in collect_wrapped(tbl, "tr") {
            let trpr = wchild(tr, "trPr");
            if trpr.map(|p| wchild(p, "del").is_some()).unwrap_or(false) {
                continue;
            }
            let before: usize = trpr
                .and_then(|p| wval(p, "gridBefore"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0)
                .min(MAX_TABLE_COLS);
            let after: usize = trpr
                .and_then(|p| wval(p, "gridAfter"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0)
                .min(MAX_TABLE_COLS);
            let is_header = trpr.and_then(|p| on_off(wchild(p, "tblHeader"))).unwrap_or(false);
            if is_header && !header_done {
                header_rows += 1;
            } else {
                header_done = true;
            }
            let mut col = before;
            let mut cells: Vec<Cell> = vec![];
            for tc in collect_wrapped(tr, "tc") {
                if col >= MAX_TABLE_COLS {
                    truncated_cols = true;
                    break;
                }
                let tcpr = wchild(tc, "tcPr");
                let raw_span: usize = tcpr
                    .and_then(|p| wval(p, "gridSpan"))
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, MAX_TABLE_COLS);
                let span = raw_span.min(MAX_TABLE_COLS - col);
                if raw_span > span {
                    truncated_cols = true;
                }
                let vm = match tcpr.and_then(|p| wchild(p, "vMerge")) {
                    None => 0,
                    Some(v) => {
                        if attr(v, "val") == Some("restart") {
                            1
                        } else {
                            2
                        }
                    }
                };
                let hm = tcpr.and_then(|p| wchild(p, "hMerge")).map(|h| attr(h, "val") != Some("restart")).unwrap_or(false);
                if hm {
                    if let Some(last) = cells.last_mut() {
                        last.span = last.span.saturating_add(span).min(MAX_TABLE_COLS);
                        col = col.saturating_add(span).min(MAX_TABLE_COLS);
                        continue;
                    }
                }
                let mut blocks = vec![];
                self.convert_blocks(tc, &mut blocks);
                let parts = self.simple_render(&blocks, Mode { table: true, ..Default::default() });
                let text = parts.join("\\par ");
                let needs_p = parts.len() > 1
                    || ["\\newline", "\\includegraphics", "\\begin{", "\\[", "\\par"].iter().any(|k| text.contains(k))
                    || text.chars().count() > 60;
                let align = blocks
                    .iter()
                    .find_map(|b| if let Block::Para(p) = b { Some(p.align) } else { None })
                    .unwrap_or(Align::Left);
                cells.push(Cell { col, span, vm, text, needs_p, rowspan: 1, align });
                col = col.saturating_add(span);
            }
            row_ends.push(col.saturating_add(after).min(MAX_TABLE_COLS));
            rows.push(cells);
        }
        self.in_table -= 1;
        self.depth -= 1;
        if truncated_cols {
            self.warn(format!("A table has more than {MAX_TABLE_COLS} columns; extra columns were truncated."));
        }
        if rows.is_empty() {
            return None;
        }
        let ncols = grid.len().max(row_ends.iter().copied().max().unwrap_or(0)).min(MAX_TABLE_COLS);
        if ncols == 0 {
            return None;
        }
        // vertical spans in O(rows * cols)
        let mut active_vm: Vec<Option<(usize, usize)>> = vec![None; ncols];
        let mut vm_row_stamp: Vec<usize> = vec![usize::MAX; ncols];
        for r in 0..rows.len() {
            for ci in 0..rows[r].len() {
                let col = rows[r][ci].col;
                if col >= ncols {
                    continue;
                }
                match rows[r][ci].vm {
                    1 => {
                        active_vm[col] = Some((r, ci));
                        vm_row_stamp[col] = r;
                    }
                    2 => {
                        if let Some((sr, sci)) = active_vm[col] {
                            rows[sr][sci].rowspan += 1;
                            vm_row_stamp[col] = r;
                        }
                    }
                    _ => {
                        active_vm[col] = None;
                    }
                }
            }
            for col in 0..ncols {
                if active_vm[col].is_some() && vm_row_stamp[col] != r {
                    active_vm[col] = None;
                }
            }
        }
        let use_p = rows.iter().flatten().any(|c| c.needs_p)
            || rows.iter().any(|r| r.iter().map(|c| c.text.chars().count()).sum::<usize>() > 70);
        let widths: Vec<f64> = if use_p {
            let w: Vec<f64> = if grid.len() == ncols && grid.iter().all(|w| w.is_finite() && *w > 0.0) {
                grid.clone()
            } else {
                vec![1.0; ncols]
            };
            let total: f64 = w.iter().sum();
            let total = if total.is_finite() && total > 0.0 { total } else { ncols as f64 };
            let tw_twips = self.text_width_emu / 635.0;
            let scale = if grid.len() == ncols && total < tw_twips { total / tw_twips } else { 1.0 };
            let avail = (1.0 - 0.035 * ncols as f64).max(0.4);
            w.iter().map(|x| (x / total * avail * scale).max(0.03)).collect()
        } else {
            vec![]
        };
        let nrows = rows.len();
        let explicit_header = header_rows > 0;
        if !explicit_header
            && nrows > 1
            && look_first_row.unwrap_or(true)
            && rows[0].iter().all(|c| c.rowspan <= 1)
        {
            header_rows = 1;
        }
        if explicit_header {
            // Do not split a vMerge span across header_rows (\midrule / \endhead).
            loop {
                let mut next = header_rows;
                for (r, row) in rows.iter().enumerate().take(header_rows.min(nrows)) {
                    for c in row {
                        if c.vm == 1 && r + c.rowspan > next {
                            next = r + c.rowspan;
                        }
                    }
                }
                if next == header_rows || next >= nrows {
                    header_rows = next;
                    break;
                }
                header_rows = next;
            }
        }
        if header_rows >= nrows {
            header_rows = 0;
        }
        // column alignment (simple columns only) in O(rows * cols)
        #[derive(Clone, Copy, PartialEq)]
        enum ColAlignState {
            Empty,
            All(Align),
            Mixed,
        }
        let mut col_align = vec![ColAlignState::Empty; ncols];
        let body = if header_rows < nrows { &rows[header_rows..] } else { &rows[..] };
        for row in body {
            for c in row {
                if c.span == 1 && c.col < ncols && !c.text.trim().is_empty() {
                    col_align[c.col] = match col_align[c.col] {
                        ColAlignState::Empty => ColAlignState::All(c.align),
                        ColAlignState::All(a) if a == c.align => ColAlignState::All(a),
                        _ => ColAlignState::Mixed,
                    };
                }
            }
        }
        let aligns: Vec<&str> = col_align
            .into_iter()
            .map(|st| match st {
                ColAlignState::All(Align::Right) => "r",
                ColAlignState::All(Align::Center) => "c",
                _ => "l",
            })
            .collect();
        let col_spec = |i: usize, span: usize| -> String {
            if use_p {
                let w: f64 = widths[i..(i + span).min(ncols)].iter().sum::<f64>() + 0.035 * (span as f64 - 1.0);
                format!("p{{{}\\linewidth}}", fmt_frac(w))
            } else if span > 1 {
                "c".into()
            } else {
                aligns[i].to_string()
            }
        };
        let spec: String = (0..ncols).map(|i| col_spec(i, 1)).collect::<Vec<_>>().join("");
        let mut body_lines = vec![];
        for row in &rows {
            let mut parts = vec![];
            let mut pos = 0;
            for c in row {
                if pos >= ncols {
                    break;
                }
                while pos < c.col && pos < ncols {
                    parts.push(String::new());
                    pos += 1;
                }
                if pos >= ncols {
                    break;
                }
                let mut content = if c.vm == 2 { String::new() } else { c.text.clone() };
                if c.vm == 1 && c.rowspan > 1 {
                    content = format!("\\multirow{{{}}}{{{}}}{{{}}}", c.rowspan, if use_p { "=" } else { "*" }, content);
                }
                let span = c.span.min(ncols - pos);
                if span == 0 {
                    break;
                }
                if span > 1 {
                    content = format!("\\multicolumn{{{}}}{{{}}}{{{}}}", span, col_spec(pos, span), content);
                }
                parts.push(content);
                pos += span;
            }
            while pos < ncols {
                parts.push(String::new());
                pos += 1;
            }
            let joined = parts.join(" & ");
            if joined.trim_start().starts_with(['[', '*']) {
                body_lines.push(format!("{{}}{joined} \\\\"));
            } else {
                body_lines.push(format!("{joined} \\\\"));
            }
        }
        let mut lines = vec!["\\toprule".to_string()];
        lines.extend(body_lines[..header_rows].iter().cloned());
        if header_rows > 0 {
            lines.push("\\midrule".into());
        }
        let head_lines = lines.len();
        lines.extend(body_lines[header_rows..].iter().cloned());
        lines.push("\\bottomrule".into());
        let mut after = String::new();
        if self.in_table == 0 && !self.table_notes.is_empty() {
            let notes = std::mem::take(&mut self.table_notes);
            after.push_str(&format!("\\addtocounter{{footnote}}{{-{}}}", notes.len()));
            for n in notes {
                after.push_str(&format!("\n\\stepcounter{{footnote}}\\footnotetext{{{n}}}"));
            }
        }
        Some(TableBlock { spec, lines, head_lines: if header_rows > 0 { head_lines } else { 0 }, nrows, caption: None, after })
    }

    /// Render blocks in a restricted context (table cells, footnotes): one string per paragraph.
    fn simple_render(&mut self, blocks: &[Block], mode: Mode) -> Vec<String> {
        let mut parts = vec![];
        for b in blocks {
            match b {
                Block::Para(p) => {
                    let mut t = render_items(&p.items, mode);
                    if t.trim().is_empty() {
                        continue;
                    }
                    if let Some((num, il)) = &p.list {
                        let prefix = self.cell_list_prefix(num, *il);
                        t = format!("{prefix}{t}");
                    }
                    parts.push(t);
                }
                Block::Table(t) => parts.push(tabular(t)),
                Block::Code(c) => {
                    let lines: Vec<String> = c.lines().map(escape_text).collect();
                    let body = if mode.table {
                        lines.join("\\newline ")
                    } else {
                        omml2tex::join_tex_rows(&lines, "\\\\\n")
                    };
                    parts.push(format!("\\texttt{{{body}}}"));
                }
                Block::Raw(r) => {
                    if r.starts_with("\\[") || r.starts_with("\\begin") {
                        parts.push(r.clone());
                    }
                }
            }
        }
        parts
    }

    fn cell_list_prefix(&mut self, num: &str, il: u32) -> String {
        let il = il.min(MAX_ILVL);
        let Some(l) = self.numbering.lvl(&self.styles, num, il) else { return String::new() };
        if l.fmt == "bullet" {
            return "\\textbullet{} ".into();
        }
        let key = (num.to_string(), il);
        let n = self.cell_counts.get(&key).copied().unwrap_or(0).saturating_add(1);
        self.cell_counts.insert(key, n);
        self.cell_counts.retain(|(k, lv), _| k != num || *lv <= il);
        let v = l.start.saturating_add(n.saturating_sub(1)).min(MAX_LIST_START);
        format!("{}. ", format_number(&l.fmt, v))
    }
}

fn format_number(fmt: &str, v: u32) -> String {
    match fmt {
        "lowerLetter" => letters(v).to_ascii_lowercase(),
        "upperLetter" => letters(v),
        "lowerRoman" => roman(v).to_ascii_lowercase(),
        "upperRoman" => roman(v),
        _ => v.to_string(),
    }
}

fn letters(v: u32) -> String {
    if v == 0 || v > 702 {
        return v.to_string();
    }
    let c = (b'A' + ((v - 1) % 26) as u8) as char;
    std::iter::repeat_n(c, ((v - 1) / 26 + 1) as usize).collect()
}

fn roman(mut v: u32) -> String {
    if v == 0 || v > 3999 {
        return v.to_string();
    }
    let t = [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")];
    let mut s = String::new();
    for (n, r) in t {
        while v >= n {
            s.push_str(r);
            v -= n;
        }
    }
    s
}

/// Children named `name`, looking through `w:sdt`/`w:customXml`/`w:ins` wrappers.
fn collect_wrapped<'x>(n: Node<'x, 'x>, name: &str) -> Vec<Node<'x, 'x>> {
    let mut v = vec![];
    collect_wrapped_inner(n, name, 0, &mut v);
    v
}

fn collect_wrapped_inner<'x>(n: Node<'x, 'x>, name: &str, depth: u32, out: &mut Vec<Node<'x, 'x>>) {
    if depth >= MAX_INLINE_DEPTH {
        return;
    }
    for c in elements(n) {
        if is_w(c, name) {
            out.push(c);
        } else if is_w(c, "sdt") {
            if let Some(sc) = wchild(c, "sdtContent") {
                collect_wrapped_inner(sc, name, depth + 1, out);
            }
        } else if is_w(c, "customXml") || is_w(c, "ins") || is_w(c, "moveTo") {
            collect_wrapped_inner(c, name, depth + 1, out);
        } else if local(c) == "AlternateContent" {
            if let Some(ch) = choose_alternate(c) {
                collect_wrapped_inner(ch, name, depth + 1, out);
            }
        }
    }
}

fn choose_alternate<'x>(ac: Node<'x, 'x>) -> Option<Node<'x, 'x>> {
    elements(ac)
        .find(|c| local(*c) == "Choice" && c.has_children())
        .or_else(|| elements(ac).find(|c| local(*c) == "Fallback"))
}

/// Walk descendants respecting `<mc:AlternateContent>` (picking only the chosen branch, never both)
/// and optionally stopping descent inside `<w:txbxContent>`.
fn walk_alt_aware<'x>(n: Node<'x, 'x>, stop_inside_txbx: bool, depth: u32, f: &mut impl FnMut(Node<'x, 'x>)) {
    if depth >= MAX_INLINE_DEPTH {
        return;
    }
    for c in elements(n) {
        if local(c) == "AlternateContent" {
            if let Some(ch) = choose_alternate(c) {
                walk_alt_aware(ch, stop_inside_txbx, depth + 1, f);
            }
            continue;
        }
        f(c);
        if stop_inside_txbx && local(c) == "txbxContent" {
            continue;
        }
        walk_alt_aware(c, stop_inside_txbx, depth + 1, f);
    }
}

fn vml_width_emu(style: &str) -> Option<f64> {
    for part in style.split(';') {
        let mut kv = part.splitn(2, ':');
        let k = kv.next()?.trim();
        let v = kv.next().unwrap_or("").trim();
        if k.eq_ignore_ascii_case("width") {
            let unit_start = v
                .char_indices()
                .rev()
                .take_while(|(_, c)| c.is_ascii_alphabetic())
                .last()
                .map(|(i, _)| i)
                .unwrap_or(v.len());
            let (num, unit) = v.split_at(unit_start);
            let x: f64 = num.trim().parse().ok()?;
            if !x.is_finite() || x <= 0.0 {
                return None;
            }
            let emu = match unit.to_ascii_lowercase().as_str() {
                "pt" => x * 12700.0,
                "in" => x * 914400.0,
                "cm" => x * 360000.0,
                "mm" => x * 36000.0,
                "px" | "" => x * 9525.0,
                _ => return None,
            };
            return Some(emu);
        }
    }
    None
}

fn tokenize_instr(s: &str) -> Vec<String> {
    let mut v = vec![];
    let mut cur = String::new();
    let mut inq = false;
    for c in s.chars() {
        match c {
            '"' => {
                if inq || !cur.is_empty() {
                    v.push(std::mem::take(&mut cur));
                }
                inq = !inq;
            }
            c if c.is_whitespace() && !inq => {
                if !cur.is_empty() {
                    v.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        v.push(cur);
    }
    v
}

fn classify_field(instr: &str) -> FKind {
    let toks = tokenize_instr(instr);
    let Some(first) = toks.first() else { return FKind::Plain };
    match first.to_ascii_uppercase().as_str() {
        "TOC" => FKind::Toc,
        "HYPERLINK" => {
            let mut url = None;
            let mut anchor = None;
            let mut i = 1;
            while i < toks.len() {
                let t = &toks[i];
                if t.starts_with('\\') {
                    let sw = t.to_ascii_lowercase();
                    if matches!(sw.as_str(), "\\l" | "\\o" | "\\t") {
                        if sw == "\\l" {
                            anchor = toks.get(i + 1).cloned();
                        }
                        i += 2;
                        continue;
                    }
                } else if url.is_none() {
                    url = Some(t.clone());
                }
                i += 1;
            }
            let full = match (url.filter(|u| !u.is_empty()), anchor) {
                (Some(u), Some(a)) if !a.is_empty() => Some(format!("{u}#{a}")),
                (Some(u), _) => Some(u),
                _ => None,
            };
            match full {
                Some(u) if is_safe_url(&u) => FKind::Link(u),
                _ => FKind::Plain,
            }
        }
        _ => FKind::Plain,
    }
}

// ---------------------------------------------------------------------------------------------
// Inline rendering
// ---------------------------------------------------------------------------------------------

fn wrap_fmt(fmt: Fmt, s: &str) -> String {
    if fmt == Fmt::default() {
        return s.to_string();
    }
    let trimmed_start = s.trim_start_matches(' ');
    let lead = &s[..s.len() - trimmed_start.len()];
    let inner = trimmed_start.trim_end_matches(' ');
    let trail = &trimmed_start[inner.len()..];
    if inner.is_empty() {
        return s.to_string();
    }
    let mut r = inner.to_string();
    if fmt.sup {
        r = format!("\\textsuperscript{{{r}}}");
    } else if fmt.sub {
        r = format!("\\textsubscript{{{r}}}");
    }
    if fmt.s && fmt.u {
        r = format!("\\uline{{\\mbox{{\\sout{{{r}}}}}}}");
    } else if fmt.s {
        r = format!("\\sout{{{r}}}");
    } else if fmt.u {
        r = format!("\\uline{{{r}}}");
    }
    if fmt.sc {
        r = format!("\\textsc{{{r}}}");
    }
    if fmt.i {
        r = format!("\\textit{{{r}}}");
    }
    if fmt.b {
        r = format!("\\textbf{{{r}}}");
    }
    if fmt.tt {
        r = format!("\\texttt{{{r}}}");
    }
    format!("{lead}{r}{trail}")
}

fn items_is_empty(items: &[Inl]) -> bool {
    !items.iter().any(|it| match it {
        Inl::Txt(_, t) => !t.trim().is_empty(),
        Inl::Image(i) => !i.trim().is_empty(),
        Inl::Display(d) => !d.trim().is_empty(),
        Inl::Note(n) => !n.is_empty(),
        Inl::Break | Inl::PageBreak => false,
    })
}

fn display_to_inline(d: &str) -> String {
    let t = d.trim();
    let inner = if let Some(s) = t.strip_prefix("\\[").and_then(|s| s.strip_suffix("\\]")) {
        s.trim().replace('\n', " ")
    } else if let Some(s) = t.strip_prefix("\\begin{align*}").and_then(|s| s.strip_suffix("\\end{align*}")) {
        format!("\\begin{{aligned}} {} \\end{{aligned}}", s.trim().replace('\n', " "))
    } else if let Some(s) = t.strip_prefix("\\begin{gather*}").and_then(|s| s.strip_suffix("\\end{gather*}")) {
        format!("\\begin{{gathered}} {} \\end{{gathered}}", s.trim().replace('\n', " "))
    } else {
        t.replace('\n', " ")
    };
    if inner.is_empty() {
        String::new()
    } else {
        format!("${inner}$")
    }
}

fn render_raw(items: &[Inl]) -> String {
    let mut s = String::new();
    for it in items {
        match it {
            Inl::Txt(_, t) => s.push_str(t),
            Inl::Break | Inl::PageBreak => s.push('\n'),
            Inl::Display(d) => s.push_str(d),
            Inl::Image(i) => s.push_str(i),
            Inl::Note(_) => {}
        }
    }
    s
}

fn render_items(items: &[Inl], mode: Mode) -> String {
    // 1. normalise into (fmt, text) segments, breaks and displays
    enum Seg {
        T(Fmt, String),
        Br,
        D(String),
    }
    let mut segs: Vec<Seg> = vec![];
    for it in items {
        let (fmt, text) = match it {
            Inl::Txt(f, t) => (*f, t.clone()),
            Inl::Image(i) => (Fmt::default(), i.clone()),
            Inl::Note(n) => {
                if mode.no_notes || n.is_empty() {
                    continue;
                }
                let cmd = if mode.thanks { "thanks" } else { "footnote" };
                (Fmt::default(), format!("\\{cmd}{{{n}}}"))
            }
            Inl::Break | Inl::PageBreak => {
                if mode.single_line {
                    (Fmt::default(), " ".to_string())
                } else {
                    segs.push(Seg::Br);
                    continue;
                }
            }
            Inl::Display(d) => {
                if mode.single_line || mode.thanks {
                    let inline = display_to_inline(d);
                    if inline.is_empty() {
                        continue;
                    }
                    (Fmt::default(), inline)
                } else {
                    segs.push(Seg::D(d.clone()));
                    continue;
                }
            }
        };
        if let Some(Seg::T(f, t)) = segs.last_mut() {
            if *f == fmt {
                if ends_with_math(t) && text.starts_with('$') {
                    t.push_str("{}");
                }
                t.push_str(&text);
                continue;
            }
        }
        segs.push(Seg::T(fmt, text));
    }
    // 2. output
    let mut out = String::new();
    let mut pending_breaks = 0usize;
    let mut started = false;
    for s in segs {
        match s {
            Seg::Br => pending_breaks += 1,
            Seg::D(d) => {
                pending_breaks = 0;
                out.push('\n');
                out.push_str(&d);
                out.push('\n');
                started = true;
            }
            Seg::T(f, t) => {
                if !started {
                    pending_breaks = 0;
                }
                if pending_breaks > 0 && !t.trim().is_empty() {
                    if mode.table {
                        out.push_str(&vec!["\\newline"; pending_breaks].join("\\mbox{}"));
                        out.push(' ');
                    } else if pending_breaks == 1 {
                        out.push_str("\\\\\n");
                    } else {
                        out.push_str(&format!("\\\\[{}\\baselineskip]\n", pending_breaks - 1));
                    }
                    pending_breaks = 0;
                }
                if t.trim().is_empty() && !started {
                    continue;
                }
                let w = wrap_fmt(f, &t);
                let after_nl = out.ends_with("\\\\\n") || out.ends_with("]\n") || out.ends_with('\n');
                if !mode.table && out.ends_with("\\\\\n") && w.trim_start().starts_with(['[', '*']) {
                    out.push_str("{}");
                }
                if ends_with_math(&out) && w.starts_with('$') {
                    out.push_str("{}");
                }
                if after_nl {
                    out.push_str(w.trim_start());
                } else {
                    out.push_str(&w);
                }
                started = true;
            }
        }
    }
    out.trim().to_string()
}

// ---------------------------------------------------------------------------------------------
// Block rendering
// ---------------------------------------------------------------------------------------------

fn tabular(t: &TableBlock) -> String {
    format!("\\begin{{tabular}}{{{}}}\n{}\n\\end{{tabular}}", t.spec, t.lines.join("\n"))
}

fn image_only(items: &[Inl]) -> Option<String> {
    let mut img = None;
    for it in items {
        match it {
            Inl::Image(i) => {
                if img.is_some() {
                    return None;
                }
                img = Some(i.clone());
            }
            Inl::Txt(_, t) if t.trim().is_empty() || t.trim() == "\\quad{}" => {}
            Inl::Break => {}
            _ => return None,
        }
    }
    img
}

fn caption_hint_and_text(items: &[Inl], hint: CapHint) -> (CapHint, String) {
    let mode = Mode { no_notes: true, single_line: true, ..Default::default() };
    let mut plain = String::new();
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (idx, it) in items.iter().enumerate() {
        match it {
            Inl::Txt(_, t) => {
                let start = plain.len();
                plain.push_str(t);
                spans.push((idx, start, plain.len()));
            }
            Inl::Break | Inl::PageBreak => {
                let start = plain.len();
                plain.push(' ');
                spans.push((idx, start, plain.len()));
            }
            Inl::Note(_) => {}
            Inl::Image(_) | Inl::Display(_) => break,
        }
    }
    let hint = match hint {
        CapHint::Unknown if TABLE_WORD.is_match(&plain) => CapHint::Table,
        CapHint::Unknown if FIGURE_WORD.is_match(&plain) => CapHint::Figure,
        h => h,
    };
    if let Some(m) = CAPTION_PREFIX.find(&plain) {
        let cut = m.end();
        if cut > 0 {
            let mut trimmed: Vec<Inl> = Vec::with_capacity(items.len());
            let mut span_pos = 0usize;
            for (idx, it) in items.iter().enumerate() {
                if span_pos < spans.len() && spans[span_pos].0 == idx {
                    let (_, start, end) = spans[span_pos];
                    span_pos += 1;
                    if end <= cut {
                        continue;
                    }
                    if start < cut {
                        if let Inl::Txt(f, t) = it {
                            let rest = &t[cut - start..];
                            if !rest.is_empty() {
                                trimmed.push(Inl::Txt(*f, rest.to_string()));
                            }
                        }
                        continue;
                    }
                }
                trimmed.push(it.clone());
            }
            let rendered = render_items(&trimmed, mode);
            if !rendered.trim().is_empty() {
                return (hint, rendered.trim().to_string());
            }
        }
    }
    let full = render_items(items, mode);
    (hint, strip_caption_prefix(&full))
}

fn attach_captions(blocks: &mut [Block]) {
    for i in 0..blocks.len() {
        let (hint, caption) = match &blocks[i] {
            Block::Para(p) => match p.kind {
                PKind::Caption(h) => caption_hint_and_text(&p.items, h),
                _ => continue,
            },
            _ => continue,
        };
        let order: Vec<usize> = {
            let prev = i.checked_sub(1);
            let next = if i + 1 < blocks.len() { Some(i + 1) } else { None };
            match hint {
                CapHint::Table => [next, prev].into_iter().flatten().collect(),
                _ => [prev, next].into_iter().flatten().collect(),
            }
        };
        for j in order {
            let ok = match &mut blocks[j] {
                Block::Table(t) if hint != CapHint::Figure && t.caption.is_none() => {
                    t.caption = Some(caption.clone());
                    true
                }
                Block::Para(p)
                    if hint != CapHint::Table && p.caption.is_none() && p.list.is_none() && !matches!(p.kind, PKind::Caption(_)) && image_only(&p.items).is_some() =>
                {
                    p.caption = Some(caption.clone());
                    true
                }
                _ => false,
            };
            if ok {
                if let Block::Para(p) = &mut blocks[i] {
                    p.kind = PKind::Skip;
                }
                break;
            }
        }
    }
}

struct OpenList {
    ordered: bool,
    num: String,
    has_item: bool,
}

fn ensure_line(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn ensure_blank(out: &mut String) {
    if out.is_empty() {
        return;
    }
    while !out.ends_with("\n\n") {
        out.push('\n');
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Group {
    Quote,
    Center,
    Right,
    Abstract,
}

impl Group {
    fn env(self) -> &'static str {
        match self {
            Group::Quote => "quote",
            Group::Center => "center",
            Group::Right => "flushright",
            Group::Abstract => "abstract",
        }
    }
}

const LIST_DEFAULT_LABELS: [&str; 4] = ["\\arabic*.", "(\\alph*)", "\\roman*.", "\\Alph*."];

fn label_cmd(fmt: &str) -> &'static str {
    match fmt {
        "lowerLetter" => "\\alph",
        "upperLetter" => "\\Alph",
        "lowerRoman" => "\\roman",
        "upperRoman" => "\\Roman",
        _ => "\\arabic",
    }
}

struct Renderer<'c> {
    numbering: &'c Numbering,
    styles: &'c Styles,
    out: String,
    lists: Vec<OpenList>,
    counts: HashMap<(String, u32), u32>,
    group: Option<Group>,
    group_fresh: bool,
    enumitem: bool,
}

impl<'c> Renderer<'c> {
    fn close_group(&mut self) {
        if let Some(g) = self.group.take() {
            ensure_line(&mut self.out);
            self.out.push_str(&format!("\\end{{{}}}", g.env()));
        }
    }

    fn close_lists(&mut self, to: usize) {
        while self.lists.len() > to {
            let l = self.lists.pop().unwrap();
            ensure_line(&mut self.out);
            self.out.push_str(if l.ordered { "\\end{enumerate}" } else { "\\end{itemize}" });
        }
    }

    fn close_all(&mut self) {
        self.close_lists(0);
        self.close_group();
    }

    fn open_group(&mut self, g: Option<Group>) {
        if self.group == g {
            return;
        }
        self.close_group();
        if let Some(g) = g {
            ensure_blank(&mut self.out);
            self.out.push_str(&format!("\\begin{{{}}}\n", g.env()));
            self.group = Some(g);
            self.group_fresh = true;
        }
    }

    fn para_text(&mut self, text: &str) {
        if self.group.is_some() && self.group_fresh {
            self.group_fresh = false;
        } else {
            ensure_blank(&mut self.out);
        }
        self.out.push_str(text);
    }

    fn block(&mut self, s: &str) {
        self.close_all();
        ensure_blank(&mut self.out);
        self.out.push_str(s);
    }

    fn list_item(&mut self, num: &str, ilvl: u32, text: &str) {
        let ilvl = ilvl.min(MAX_ILVL);
        let level = ilvl.min(3) as usize;
        let lvl = self.numbering.lvl(self.styles, num, ilvl);
        let ordered = lvl.as_ref().map(|l| l.fmt != "bullet").unwrap_or(false);
        self.close_group();
        self.close_lists(level + 1);
        if self.lists.len() == level + 1 {
            let top = self.lists.last().unwrap();
            if top.ordered != ordered || (ordered && top.num != num) {
                self.close_lists(level);
            }
        }
        while self.lists.len() < level + 1 {
            let this_level = self.lists.len();
            let il = if this_level == level { ilvl } else { this_level as u32 };
            let (ord, l) = if this_level == level {
                (ordered, lvl.clone())
            } else {
                let l = self.numbering.lvl(self.styles, num, il);
                (l.as_ref().map(|l| l.fmt != "bullet").unwrap_or(false), l)
            };
            if let Some(top) = self.lists.last_mut() {
                if !top.has_item {
                    ensure_line(&mut self.out);
                    self.out.push_str("\\item[]");
                    top.has_item = true;
                }
                ensure_line(&mut self.out);
            } else {
                ensure_blank(&mut self.out);
            }
            if ord {
                let depth = self.lists.iter().filter(|l| l.ordered).count() + 1;
                let mut opts = vec![];
                if let Some(l) = &l {
                    let label = enum_label_with_parents(l, il, depth, |p_ilvl| {
                        self.numbering.lvl(self.styles, num, p_ilvl).map(|pl| pl.fmt)
                    });
                    if depth <= 4 && label != LIST_DEFAULT_LABELS[depth - 1] {
                        if label.contains(',') || label.contains('=') || label.contains(']') || label.contains('[') {
                            opts.push(format!("label={{{label}}}"));
                        } else {
                            opts.push(format!("label={label}"));
                        }
                    }
                    let count = self.counts.get(&(num.to_string(), il)).copied().unwrap_or(0);
                    let start = l.start.saturating_add(count).min(MAX_LIST_START);
                    if start != 1 {
                        opts.push(format!("start={start}"));
                    }
                }
                if opts.is_empty() {
                    self.out.push_str("\\begin{enumerate}");
                } else {
                    self.enumitem = true;
                    self.out.push_str(&format!("\\begin{{enumerate}}[{}]", opts.join(", ")));
                }
            } else {
                self.out.push_str("\\begin{itemize}");
            }
            self.lists.push(OpenList { ordered: ord, num: num.to_string(), has_item: false });
        }
        ensure_line(&mut self.out);
        self.out.push_str("\\item");
        if !text.is_empty() {
            if text.starts_with('[') {
                self.out.push_str("{}");
            }
            self.out.push(' ');
            self.out.push_str(text);
        }
        if let Some(top) = self.lists.last_mut() {
            top.has_item = true;
        }
        let key = (num.to_string(), ilvl);
        let entry = self.counts.entry(key).or_insert(0);
        *entry = entry.saturating_add(1);
        self.counts.retain(|(k, l), _| k != num || *l <= ilvl);
    }
}

#[cfg(test)]
fn enum_label(l: &Lvl, ilvl: u32, depth: usize) -> String {
    enum_label_with_parents(l, ilvl, depth, |_| None)
}

fn enum_label_with_parents(l: &Lvl, ilvl: u32, depth: usize, parent_fmt: impl Fn(u32) -> Option<String>) -> String {
    let own = ilvl.min(MAX_ILVL) + 1;
    let mut s = String::new();
    let chars: Vec<char> = l.text.chars().collect();
    let mut i = 0;
    let mut lit = String::new();
    let flush = |lit: &mut String, s: &mut String| {
        if !lit.is_empty() {
            s.push_str(&escape_text(lit));
            lit.clear();
        }
    };
    while i < chars.len() {
        if chars[i] == '%' && i + 1 < chars.len() && ('1'..='9').contains(&chars[i + 1]) {
            flush(&mut lit, &mut s);
            let k = chars[i + 1].to_digit(10).unwrap_or(1);
            if k == own {
                s.push_str(label_cmd(&l.fmt));
                s.push('*');
            } else if k < own {
                let d = depth as i64 - (own - k) as i64;
                if (1..=4).contains(&d) {
                    let pfmt = parent_fmt(k - 1);
                    let cmd = label_cmd(pfmt.as_deref().unwrap_or("decimal"));
                    s.push_str(&format!("{cmd}{{enum{}}}", ["i", "ii", "iii", "iv"][d as usize - 1]));
                }
            }
            i += 2;
            continue;
        }
        lit.push(chars[i]);
        i += 1;
    }
    flush(&mut lit, &mut s);
    if s.is_empty() {
        format!("{}*.", label_cmd(&l.fmt))
    } else {
        s
    }
}

struct TitleInfo {
    title: Vec<String>,
    subtitle: Vec<String>,
    author: Vec<String>,
    date: Vec<String>,
}

fn heading_cmd(level: u8) -> &'static str {
    match level {
        1 => "section",
        2 => "subsection",
        3 => "subsubsection",
        4 => "paragraph",
        _ => "subparagraph",
    }
}

fn render_body(blocks: &mut [Block], numbering: &Numbering, styles: &Styles, title: &mut TitleInfo) -> (String, bool, bool) {
    attach_captions(blocks);
    let mut r = Renderer {
        numbering,
        styles,
        out: String::new(),
        lists: vec![],
        counts: HashMap::new(),
        group: None,
        group_fresh: false,
        enumitem: false,
    };
    let mut maketitle = false;
    let mut i = 0;
    while i < blocks.len() {
        match &blocks[i] {
            Block::Para(p) => {
                match p.kind {
                    PKind::Skip => {}
                    PKind::Title | PKind::Subtitle | PKind::Author | PKind::Date => {
                        let mode = Mode { thanks: true, ..Default::default() };
                        let text = render_items(&p.items, mode);
                        match p.kind {
                            PKind::Title => title.title.push(text),
                            PKind::Subtitle => title.subtitle.push(text),
                            PKind::Author => title.author.push(text),
                            _ => title.date.push(text),
                        }
                        if !maketitle {
                            maketitle = true;
                            r.block("\\maketitle");
                        }
                    }
                    PKind::Heading(l) => {
                        let text = render_items(&p.items, Mode { single_line: true, ..Default::default() });
                        let short = render_items(&p.items, Mode { single_line: true, no_notes: true, ..Default::default() });
                        let cmd = heading_cmd(l);
                        if text == short {
                            r.block(&format!("\\{cmd}{{{text}}}"));
                        } else if short.contains(']') {
                            r.block(&format!("\\{cmd}[{{{short}}}]{{{text}}}"));
                        } else {
                            r.block(&format!("\\{cmd}[{short}]{{{text}}}"));
                        }
                    }
                    _ => {
                        let img = image_only(&p.items);
                        if let (Some(img), Some(cap)) = (&img, &p.caption) {
                            r.block(&format!("\\begin{{figure}}[htbp]\n\\centering\n{img}\n\\caption{{{cap}}}\n\\end{{figure}}"));
                        } else if let Some((num, il)) = &p.list {
                            let text = render_items(&p.items, Mode::default());
                            r.list_item(num, *il, &text);
                        } else if p.cont && !r.lists.is_empty() {
                            let text = render_items(&p.items, Mode::default());
                            r.close_group();
                            if let Some(top) = r.lists.last_mut() {
                                if !top.has_item {
                                    ensure_line(&mut r.out);
                                    r.out.push_str("\\item[]");
                                    top.has_item = true;
                                }
                            }
                            ensure_blank(&mut r.out);
                            r.out.push_str(&text);
                        } else {
                            r.close_lists(0);
                            let text = render_items(&p.items, Mode::default());
                            let g = match p.kind {
                                PKind::Quote => Some(Group::Quote),
                                PKind::Abstract => Some(Group::Abstract),
                                _ => match p.align {
                                    Align::Center => Some(Group::Center),
                                    Align::Right => Some(Group::Right),
                                    Align::Left => None,
                                },
                            };
                            r.open_group(g);
                            r.para_text(&text);
                        }
                    }
                }
            }
            Block::Raw(s) => {
                if (s.starts_with("\\[") || s.starts_with("\\begin{align") || s.starts_with("\\begin{gather")) && !r.lists.is_empty() {
                    ensure_line(&mut r.out);
                    r.out.push_str(s);
                } else {
                    r.block(s);
                }
            }
            Block::Code(_) => {
                let mut code = vec![];
                while i < blocks.len() {
                    if let Block::Code(c) = &blocks[i] {
                        code.push(c.replace("\\end{verbatim}", "\\end {verbatim}"));
                        i += 1;
                    } else {
                        break;
                    }
                }
                r.block(&format!("\\begin{{verbatim}}\n{}\n\\end{{verbatim}}", code.join("\n").trim_end()));
                continue;
            }
            Block::Table(t) => {
                let s = if t.nrows > 30 {
                    let mut s = format!("\\begin{{longtable}}{{{}}}\n", t.spec);
                    if t.head_lines > 0 {
                        let head = t.lines[..t.head_lines].join("\n");
                        if let Some(c) = &t.caption {
                            s.push_str(&format!("\\caption{{{c}}}\\\\\n"));
                            s.push_str(&head);
                            s.push_str("\n\\endfirsthead\n");
                            s.push_str(&head);
                            s.push_str("\n\\endhead\n");
                        } else {
                            s.push_str(&head);
                            s.push_str("\n\\endhead\n");
                        }
                        s.push_str(&t.lines[t.head_lines..].join("\n"));
                    } else {
                        if let Some(c) = &t.caption {
                            s.push_str(&format!("\\caption{{{c}}}\\\\\n"));
                        }
                        s.push_str(&t.lines.join("\n"));
                    }
                    s.push_str("\n\\end{longtable}");
                    s
                } else if let Some(c) = &t.caption {
                    format!("\\begin{{table}}[htbp]\n\\centering\n\\caption{{{c}}}\n{}\n\\end{{table}}", tabular(t))
                } else {
                    format!("\\begin{{center}}\n{}\n\\end{{center}}", tabular(t))
                };
                r.block(&s);
                if !t.after.is_empty() {
                    ensure_line(&mut r.out);
                    r.out.push_str(&t.after);
                }
            }
        }
        i += 1;
    }
    r.close_all();
    (r.out, r.enumitem, maketitle)
}

// ---------------------------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------------------------

fn parse_doc(s: &str) -> Option<Document<'_>> {
    Document::parse_with_options(s, XML_OPTS).ok()
}

fn notes_map<'a>(doc: Option<&'a Document<'a>>, name: &str) -> HashMap<String, Node<'a, 'a>> {
    let mut m = HashMap::new();
    if let Some(doc) = doc {
        for n in doc.root_element().children().filter(|c| is_w(*c, name)) {
            if matches!(attr(n, "type"), Some("separator") | Some("continuationSeparator") | Some("continuationNotice")) {
                continue;
            }
            if let Some(id) = attr(n, "id") {
                m.insert(id.to_string(), n);
            }
        }
    }
    m
}

pub fn convert(docx: &Path, out_dir: &Path, media_dir: &str) -> anyhow::Result<ImportResult> {
    let media_dir = validate_media_dir(media_dir)?;
    let mut pkg = Package::open(docx)?;
    // main document part
    let initial_part = pkg
        .read_str("_rels/.rels")
        .map(|x| parse_rels(&x))
        .and_then(|rels| {
            rels.values()
                .find(|r| r.rtype.ends_with("/officeDocument"))
                .map(|r| resolve_part("", &r.target))
        })
        .unwrap_or_else(|| "word/document.xml".to_string());
    let (main_part, doc_xml) = match pkg.read_str(&initial_part) {
        Some(x) => (initial_part, x),
        None => {
            let fallback = "word/document.xml".to_string();
            let x = pkg
                .read_str(&fallback)
                .ok_or_else(|| anyhow::anyhow!("{} does not look like a Word document (word/document.xml is missing)", docx.display()))?;
            (fallback, x)
        }
    };
    let doc_dir = dir_of(&main_part).to_string();
    let rels_part = rels_path_for(&main_part);
    let rels = Rc::new(pkg.read_str(&rels_part).map(|x| parse_rels(&x)).unwrap_or_default());
    let part_for = |suffix: &str, default: &str| -> String {
        rels.values()
            .find(|r| r.rtype.ends_with(suffix))
            .map(|r| resolve_part(&doc_dir, &r.target))
            .unwrap_or_else(|| default.to_string())
    };
    let styles_part = part_for("/styles", "word/styles.xml");
    let numbering_part = part_for("/numbering", "word/numbering.xml");
    let footnotes_part = part_for("/footnotes", "word/footnotes.xml");
    let endnotes_part = part_for("/endnotes", "word/endnotes.xml");

    let footnote_rels = Rc::new(
        pkg.read_str(&rels_path_for(&footnotes_part))
            .map(|x| parse_rels(&x))
            .unwrap_or_default(),
    );
    let footnote_dir = dir_of(&footnotes_part).to_string();
    let endnote_rels = Rc::new(
        pkg.read_str(&rels_path_for(&endnotes_part))
            .map(|x| parse_rels(&x))
            .unwrap_or_default(),
    );
    let endnote_dir = dir_of(&endnotes_part).to_string();

    let mut warnings = vec![];
    let mut warnings_seen = HashSet::new();
    let styles_xml = pkg.read_str(&styles_part);
    let numbering_xml = pkg.read_str(&numbering_part);
    let foot_xml = pkg.read_str(&footnotes_part);
    let end_xml = pkg.read_str(&endnotes_part);
    let core_xml = pkg.read_str("docProps/core.xml");

    let doc = Document::parse_with_options(&doc_xml, XML_OPTS)
        .map_err(|e| anyhow::anyhow!("the Word document is corrupt (document.xml: {e})"))?;
    let styles = Styles::parse(styles_xml.as_deref());
    let numbering = Numbering::parse(numbering_xml.as_deref());
    let foot_doc = foot_xml.as_deref().and_then(parse_doc);
    let end_doc = end_xml.as_deref().and_then(parse_doc);
    if foot_xml.is_some() && foot_doc.is_none() {
        let msg = "The footnotes part is corrupt; footnotes were skipped.".to_string();
        if warnings_seen.insert(msg.clone()) {
            warnings.push(msg);
        }
    }
    let creator = core_xml.as_deref().and_then(|x| {
        let d = Document::parse_with_options(x, XML_OPTS).ok()?;
        let c = d.descendants().find(|n| n.is_element() && local(*n) == "creator")?.text()?.trim().to_string();
        if c.is_empty() {
            None
        } else {
            Some(c)
        }
    });

    let body = doc
        .root_element()
        .children()
        .find(|c| is_w(*c, "body"))
        .ok_or_else(|| anyhow::anyhow!("the Word document has no body"))?;

    // text width from the last section properties
    let mut text_width_emu = 9360.0 * 635.0;
    if let Some(sp) = wchild(body, "sectPr") {
        let w = wchild(sp, "pgSz").and_then(|p| attr(p, "w")).and_then(|v| v.parse::<f64>().ok());
        let m = wchild(sp, "pgMar");
        let l = m.and_then(|m| attr(m, "left").or(attr(m, "start"))).and_then(|v| v.parse::<f64>().ok()).unwrap_or(1440.0);
        let r = m.and_then(|m| attr(m, "right").or(attr(m, "end"))).and_then(|v| v.parse::<f64>().ok()).unwrap_or(1440.0);
        if let Some(w) = w {
            let tw = (w - l - r) * 635.0;
            if w.is_finite() && l.is_finite() && r.is_finite() && tw.is_finite() && tw > 1000.0 * 635.0 {
                text_width_emu = tw;
            }
        }
    }

    let mut conv = Conv {
        pkg,
        rels,
        footnote_rels,
        footnote_dir,
        endnote_rels,
        endnote_dir,
        doc_dir,
        styles,
        numbering,
        footnotes: notes_map(foot_doc.as_ref(), "footnote"),
        endnotes: notes_map(end_doc.as_ref(), "endnote"),
        out_dir: out_dir.to_path_buf(),
        media_dir,
        images: vec![],
        media_written: HashMap::new(),
        used_names: HashSet::new(),
        warnings,
        warnings_seen,
        math: false,
        enumitem: false,
        text_width_emu,
        fields: vec![],
        field_instrs: 0,
        field_tocs: 0,
        field_links: 0,
        serial: 0,
        in_table: 0,
        table_notes: vec![],
        pending: vec![],
        toc_done: false,
        headings_numbered: false,
        raw_mode: false,
        in_link: false,
        depth: 0,
        inline_depth: 0,
        cell_counts: HashMap::new(),
    };
    let mut blocks = vec![];
    conv.convert_blocks(body, &mut blocks);
    if !conv.pending.is_empty() {
        let p = std::mem::take(&mut conv.pending);
        blocks.extend(p);
    }

    let mut title = TitleInfo { title: vec![], subtitle: vec![], author: vec![], date: vec![] };
    let (body_tex, enumitem, has_maketitle) = render_body(&mut blocks, &conv.numbering, &conv.styles, &mut title);
    conv.enumitem |= enumitem;
    let has_headings = blocks.iter().any(|b| matches!(b, Block::Para(Para { kind: PKind::Heading(_), .. })));

    // title block
    let mut title_tex = String::new();
    if has_maketitle {
        let mut t = omml2tex::join_tex_rows(&title.title, " \\\\ ");
        if t.is_empty() && !title.subtitle.is_empty() {
            t = title.subtitle.remove(0);
        }
        for s in &title.subtitle {
            t.push_str(&format!(" \\\\ \\large {s}"));
        }
        title_tex.push_str(&format!("\\title{{{t}}}\n"));
        let author = if !title.author.is_empty() {
            title.author.join(" \\and ")
        } else {
            creator.as_deref().map(escape_text).unwrap_or_default()
        };
        title_tex.push_str(&format!("\\author{{{author}}}\n"));
        title_tex.push_str(&format!("\\date{{{}}}\n", omml2tex::join_tex_rows(&title.date, " \\\\ ")));
    }

    let any_contains = |needle: &str| title_tex.contains(needle) || body_tex.contains(needle);
    let has_cjk = needs_xelatex(&title_tex) || needs_xelatex(&body_tex);
    let xelatex = has_cjk
        || !title_tex.chars().all(pdflatex_safe_char)
        || !body_tex.chars().all(pdflatex_safe_char);
    let mut pre = String::from("\\documentclass{article}\n");
    if xelatex {
        if has_cjk {
            pre.push_str("\\usepackage[UTF8,scheme=plain]{ctex}\n");
            let hangul = title_tex
                .chars()
                .chain(body_tex.chars())
                .any(|c| ('\u{AC00}'..='\u{D7AF}').contains(&c));
            let han = title_tex
                .chars()
                .chain(body_tex.chars())
                .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
            if hangul && !han {
                pre.push_str("\\IfFontExistsTF{Malgun Gothic}{\\setCJKmainfont{Malgun Gothic}}{}\n");
            }
        } else {
            pre.push_str("\\usepackage{fontspec}\n");
        }
    } else {
        pre.push_str("\\usepackage[T1]{fontenc}\n\\usepackage{lmodern}\n");
    }
    if conv.math || any_contains("\\[") || any_contains("$") {
        pre.push_str("\\usepackage{amsmath}\n\\usepackage{amssymb}\n");
    }
    if any_contains("\\includegraphics") {
        pre.push_str("\\usepackage{graphicx}\n");
    }
    if any_contains("\\toprule") {
        pre.push_str("\\usepackage{booktabs}\n");
    }
    if any_contains("\\begin{longtable}") {
        pre.push_str("\\usepackage{longtable}\n");
    }
    if any_contains("\\multirow{") {
        pre.push_str("\\usepackage{multirow}\n");
    }
    if conv.enumitem {
        pre.push_str("\\usepackage{enumitem}\n");
    }
    if any_contains("\\uline{") || any_contains("\\sout{") {
        pre.push_str("\\usepackage[normalem]{ulem}\n");
    }
    if any_contains("\\href{") {
        pre.push_str("\\usepackage[colorlinks=true,urlcolor=blue,linkcolor=black]{hyperref}\n");
    }
    if has_headings && !conv.headings_numbered {
        pre.push_str("\\setcounter{secnumdepth}{0} % the headings are not numbered in the Word document\n");
    }
    pre.push_str(&title_tex);
    let latex = format!("{pre}\n\\begin{{document}}\n\n{}\n\n\\end{{document}}\n", body_tex.trim());

    Ok(ImportResult {
        latex,
        engine: if xelatex { "xelatex".into() } else { "pdflatex".into() },
        images: conv.images,
        warnings: conv.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_specials() {
        assert_eq!(escape_text("a & b_c 100% #1 $x {y} ~ ^ \\"), "a \\& b\\_c 100\\% \\#1 \\$x \\{y\\} \\textasciitilde{} \\textasciicircum{} \\textbackslash{}");
        assert_eq!(escape_text("“quoted” ‘s’ – — …"), "``quoted'' `s' -- --- \\ldots{}");
        assert_eq!(escape_text("say \"hi\""), "say ``hi''");
        assert_eq!(escape_text("a--b <<c>>"), "a-{}-b <{}<c>{}>");
        assert_eq!(escape_text("α ≤ β"), "$\\alpha$ $\\leq$ $\\beta$");
        assert_eq!(escape_text("café naïve"), "café naïve");
    }

    #[test]
    fn caption_prefix() {
        assert_eq!(strip_caption_prefix("Figure 1: A cat"), "A cat");
        assert_eq!(strip_caption_prefix("Table 2.1 -- Results"), "Results");
        assert_eq!(strip_caption_prefix("图 3 结果"), "结果");
        assert_eq!(strip_caption_prefix("Overview"), "Overview");
    }

    #[test]
    fn fmt_wrap_moves_spaces_out() {
        let f = Fmt { b: true, i: true, ..Default::default() };
        assert_eq!(wrap_fmt(f, " bold "), " \\textbf{\\textit{bold}} ");
    }

    #[test]
    fn hyperlink_field_parsing() {
        match classify_field(" HYPERLINK \"https://example.com/a b\" \\o \"tip\" ") {
            FKind::Link(u) => assert_eq!(u, "https://example.com/a b"),
            _ => panic!(),
        }
        assert!(matches!(classify_field("HYPERLINK \\l \"_Toc1\""), FKind::Plain));
        assert!(matches!(classify_field(" TOC \\o \"1-3\" \\h"), FKind::Toc));
        assert_eq!(escape_url("https://x.org/a b#c%d"), "https://x.org/a\\%20b\\#c\\%d");
    }

    #[test]
    fn parts_resolve() {
        assert_eq!(resolve_part("word", "media/image1.png"), "word/media/image1.png");
        assert_eq!(resolve_part("word", "/word/media/a.png"), "word/media/a.png");
        assert_eq!(resolve_part("word", "../media/a%20b.png"), "media/a b.png");
    }

    #[test]
    fn numbers_and_labels() {
        assert_eq!(roman(14), "XIV");
        assert_eq!(letters(28), "BB");
        let l = Lvl { fmt: "lowerLetter".into(), start: 1, text: "%2)".into() };
        assert_eq!(enum_label(&l, 1, 2), "\\alph*)");
        let l = Lvl { fmt: "decimal".into(), start: 1, text: "%1.".into() };
        assert_eq!(enum_label(&l, 0, 1), "\\arabic*.");
    }

    #[test]
    fn render_breaks() {
        let items = vec![
            Inl::Break,
            Inl::Txt(Fmt::default(), "a".into()),
            Inl::Break,
            Inl::Break,
            Inl::Txt(Fmt::default(), "[b]".into()),
            Inl::Break,
        ];
        assert_eq!(render_items(&items, Mode::default()), "a\\\\[1\\baselineskip]\n[b]");
        let items = vec![Inl::Txt(Fmt::default(), "a".into()), Inl::Break, Inl::Txt(Fmt::default(), "*b".into())];
        assert_eq!(render_items(&items, Mode::default()), "a\\\\\n{}*b");
        assert_eq!(render_items(&items, Mode { table: true, ..Default::default() }), "a\\newline *b");
    }

    #[test]
    fn missing_file_is_an_error() {
        let r = convert(Path::new("Z:/definitely/missing.docx"), Path::new("."), "figures");
        assert!(r.is_err());
    }

    #[test]
    fn validate_media_dir_rejects_traversal_and_unsafe_paths() {
        assert_eq!(validate_media_dir("").unwrap(), "");
        assert_eq!(validate_media_dir("figures").unwrap(), "figures");
        assert_eq!(validate_media_dir("figures/").unwrap(), "figures");
        assert_eq!(validate_media_dir("assets/figures").unwrap(), "assets/figures");
        for bad in [
            "..",
            "../evil",
            "figures/../../evil",
            ".",
            "./figures",
            "figures/.",
            "/etc",
            "\\server\\share",
            "C:/evil",
            "C:rel",
            "CON",
            "figures/NUL",
            "figures/foo.",
        ] {
            assert!(validate_media_dir(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn escapes_minus_ligatures_controls_and_cross_run_quotes() {
        // U+2212 merges with adjacent math symbols instead of emitting `$$`
        assert_eq!(escape_text("α−β"), "$\\alpha-\\beta$");
        assert_eq!(escape_text("a − b"), "a $-$ b");
        // Curly/ASCII ligature breaks
        assert_eq!(escape_text("!“hi”"), "!{}``hi''");
        assert_eq!(escape_text("?‘ok’"), "?{}`ok'");
        assert_eq!(escape_text("-–"), "-{}--");
        assert_eq!(escape_text("'’"), "'{}'");
        // DEL (0x7F) and C1 controls stripped
        assert_eq!(escape_text("a\u{7F}b\u{80}\u{85}\u{9F}c"), "abc");
        // Cross-run straight quote closes properly using Buf.last_char
        let mut out1 = String::new();
        let mut prev = ' ';
        escape_text_into("hello", &mut out1, &mut prev);
        let mut out2 = String::new();
        escape_text_into("\"", &mut out2, &mut prev);
        assert_eq!(out1, "hello");
        assert_eq!(out2, "''");
    }

    #[test]
    fn url_escaping_schemes_and_field_tokens() {
        assert_eq!(
            escape_url("https://x.org/a_b?c=1&d=2$e~f#g%h"),
            "https://x.org/a\\_b?c=1\\&d=2\\%24e\\~f\\#g\\%h"
        );
        assert!(is_safe_url("https://example.com"));
        assert!(is_safe_url("http://example.com"));
        assert!(is_safe_url("mailto:user@example.com"));
        assert!(is_safe_url("ftp://files.example.com/a"));
        assert!(!is_safe_url("run:calc.exe"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("file:///C:/Windows/win.ini"));
        assert!(!is_safe_url("#bookmark"));

        // Unspaced quote before URL
        assert_eq!(tokenize_instr("HYPERLINK\"https://example.com\""), vec!["HYPERLINK", "https://example.com"]);
        match classify_field("HYPERLINK\"https://example.com\"") {
            FKind::Link(u) => assert_eq!(u, "https://example.com"),
            _ => panic!("expected link"),
        }
        // Internal bookmark with empty quoted URL -> Plain
        assert!(matches!(classify_field("HYPERLINK \"\" \\l \"bm\""), FKind::Plain));
        // Unsafe scheme in field -> Plain
        assert!(matches!(classify_field("HYPERLINK \"run:calc.exe\""), FKind::Plain));
    }

    #[test]
    fn wrap_fmt_ulem_and_display_downgrade() {
        let f = Fmt { u: true, s: true, ..Default::default() };
        assert_eq!(wrap_fmt(f, "both"), "\\uline{\\mbox{\\sout{both}}}");
        let items = vec![Inl::Display("\\[\nx+1\n\\]".into())];
        assert_eq!(render_items(&items, Mode { single_line: true, ..Default::default() }), "$x+1$");
        assert_eq!(render_items(&items, Mode { thanks: true, ..Default::default() }), "$x+1$");
        let align_items = vec![Inl::Display("\\begin{align*}\na&=1 \\\\\nb&=2\n\\end{align*}".into())];
        assert_eq!(
            render_items(&align_items, Mode { single_line: true, ..Default::default() }),
            "$\\begin{aligned} a&=1 \\\\ b&=2 \\end{aligned}$"
        );
    }

    #[test]
    fn numbering_bounds_and_enum_label_parents() {
        assert_eq!(roman(0), "0");
        assert_eq!(roman(4000), "4000");
        assert_eq!(roman(u32::MAX), u32::MAX.to_string());
        assert_eq!(letters(0), "0");
        assert_eq!(letters(703), "703");
        assert_eq!(letters(u32::MAX), u32::MAX.to_string());

        // %0 is literal, not a placeholder
        let l0 = Lvl { fmt: "decimal".into(), start: 1, text: "%0-%1.".into() };
        assert_eq!(enum_label(&l0, 0, 1), "\\%0-\\arabic*.");

        // Parent level format is respected
        let l2 = Lvl { fmt: "decimal".into(), start: 1, text: "%1.%2".into() };
        let res = enum_label_with_parents(&l2, 1, 2, |p| if p == 0 { Some("upperRoman".into()) } else { None });
        assert_eq!(res, "\\Roman{enumi}.\\arabic*");
    }

    #[test]
    fn vml_width_parses_case_and_scientific_notation() {
        assert!((vml_width_emu("width:1.5e2PT").unwrap() - 150.0 * 12700.0).abs() < 1e-6);
        assert!((vml_width_emu("height:10pt; width: 2IN").unwrap() - 2.0 * 914400.0).abs() < 1e-6);
        assert!(vml_width_emu("width:-5pt").is_none());
        assert!(vml_width_emu("width:NaNpt").is_none());
    }

    #[test]
    fn formatted_captions_detect_and_strip() {
        let items = vec![
            Inl::Txt(Fmt { b: true, ..Default::default() }, "Table 1:".into()),
            Inl::Txt(Fmt::default(), " Quarterly results".into()),
        ];
        let (hint, cap) = caption_hint_and_text(&items, CapHint::Unknown);
        assert_eq!(hint, CapHint::Table);
        assert_eq!(cap, "Quarterly results");

        assert_eq!(strip_caption_prefix("\\textbf{Table 1:} Results"), "Results");
        assert_eq!(strip_caption_prefix("\\textbf{Figure 2: A chart}"), "\\textbf{A chart}");
    }

    #[test]
    fn package_open_normalizes_backslash_zip_entries() {
        let tmp = std::env::temp_dir().join(format!(
            "vt_docx_backslash_{}.docx",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        {
            let f = File::create(&tmp).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file(r"word\document.xml", opts).unwrap();
            std::io::Write::write_all(&mut z, b"<w:document/>").unwrap();
            z.finish().unwrap();
        }
        let mut pkg = Package::open(&tmp).unwrap();
        assert_eq!(pkg.read_str("word/document.xml").as_deref(), Some("<w:document/>"));
        let _ = std::fs::remove_file(&tmp);
    }
}
