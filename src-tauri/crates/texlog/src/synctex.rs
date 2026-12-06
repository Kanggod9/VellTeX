//! SyncTeX parser with forward (source → PDF) and inverse (PDF → source) search.
//!
//! Supports the SyncTeX text format written by pdfTeX, XeTeX and LuaTeX (plain `.synctex` or
//! gzip-compressed `.synctex.gz`): preamble (`Input`, `Output`, `Magnification`, `Unit`,
//! `X Offset`, `Y Offset`), content with pages `{n` … `}n`, vertical boxes `[` … `]`, horizontal
//! boxes `(` … `)`, void boxes `v`/`h`, records `x`/`k`/`g`/`$`/`r`, `!` byte-offset lines and the
//! postamble / post scriptum.
//!
//! Coordinates in the file are in scaled points relative to the top-left corner of the page (TeX's
//! 1in origin offset is already included by the engines). They are converted to PDF big points
//! with `bp = sp * unit * magnification / 1000 / 65781.76 + offset`.

use crate::pathutil;
use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// A rectangle on a PDF page in big points (1/72 in), origin at the page's top-left corner, y
/// growing downward; `(x, y)` is the rectangle's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfRect {
    pub page: u32,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A position in a source file. `file` is absolute and normalized (no `./` segments).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceLocation {
    pub file: PathBuf,
    pub line: u32,
    pub column: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    VBox,
    HBox,
    VoidV,
    VoidH,
    Char,
    Kern,
    Glue,
    Math,
    Rule,
}

impl Kind {
    fn is_hbox(self) -> bool {
        matches!(self, Kind::HBox | Kind::VoidH)
    }
    fn is_vbox(self) -> bool {
        matches!(self, Kind::VBox | Kind::VoidV)
    }
}

const NO_PARENT: u32 = u32::MAX;

/// One SyncTeX node (box or point record). Dimensions are in synctex units (usually sp).
#[derive(Debug, Clone, Copy)]
struct Rec {
    kind: Kind,
    tag: u32,
    line: u32,
    col: i32,
    h: i32,
    v: i32,
    w: i32,
    ht: i32,
    dp: i32,
    /// Index (into `recs`) of the innermost enclosing box, or `NO_PARENT`.
    parent: u32,
}

#[derive(Debug, Clone)]
struct Page {
    number: u32,
    start: usize,
    end: usize,
    /// Indices of top-level (`parent == NO_PARENT`) boxes on this page.
    top_boxes: Vec<u32>,
}

#[derive(Debug, Clone)]
struct Input {
    path: String,
    key: String,
}

/// A parsed and indexed SyncTeX file.
pub struct SyncTex {
    inputs: HashMap<u32, Input>,
    pages: Vec<Page>,
    recs: Vec<Rec>,
    /// Intrusive child-list index (built once in O(N) during `parse`):
    /// `first_child[p]` -> first child record index (or `NO_PARENT`), chained via `next_sibling`.
    first_child: Vec<u32>,
    next_sibling: Vec<u32>,
    /// Multiply a synctex value by this to get big points.
    scale: f64,
    x_off: f64,
    y_off: f64,
    base_dir: String,
}

impl std::fmt::Debug for SyncTex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncTex")
            .field("inputs", &self.inputs.len())
            .field("pages", &self.pages.len())
            .field("records", &self.recs.len())
            .field("scale", &self.scale)
            .finish()
    }
}

/// Iterator over the direct child record indices of a box node in ascending order.
struct ChildIter<'a> {
    cur: u32,
    next_sibling: &'a [u32],
}

impl Iterator for ChildIter<'_> {
    type Item = usize;
    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.cur == NO_PARENT {
            return None;
        }
        let idx = self.cur as usize;
        self.cur = self.next_sibling.get(idx).copied().unwrap_or(NO_PARENT);
        Some(idx)
    }
}

/// Scaled points per big point.
const SP_PER_BP: f64 = 65781.76;

/// Minimal byte cursor for record parsing.
struct Cur<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Cur<'a> {
    fn new(s: &'a [u8]) -> Self {
        Cur { s, i: 0 }
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn int(&mut self) -> Option<i64> {
        let mut neg = false;
        match self.peek() {
            Some(b'-') => {
                neg = true;
                self.i += 1;
            }
            Some(b'+') => self.i += 1,
            _ => {}
        }
        let start = self.i;
        let mut v: i64 = 0;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                v = v.saturating_mul(10).saturating_add(i64::from(c - b'0'));
                self.i += 1;
            } else {
                break;
            }
        }
        if self.i == start {
            return None;
        }
        Some(if neg { -v } else { v })
    }
    /// An integer, or `=` meaning "same as `prev`".
    fn int_or_same(&mut self, prev: i32) -> Option<i32> {
        if self.eat(b'=') {
            Some(prev)
        } else {
            self.int().map(clamp_i32)
        }
    }
}

fn clamp_i32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Parses a dimension like `0`, `12.5pt`, `1in` into scaled points (bare numbers are sp).
fn parse_dim_sp(s: &str) -> Option<f64> {
    let s = s.trim();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let v: f64 = num.parse().ok()?;
    let f = match unit.trim() {
        "" | "sp" => 1.0,
        "pt" => 65536.0,
        "bp" => SP_PER_BP,
        "in" => 4_736_286.72,
        "cm" => 1_864_679.81,
        "mm" => 186_467.98,
        "pc" => 786_432.0,
        "dd" => 70_124.086,
        "cc" => 841_489.04,
        _ => return None,
    };
    let res = v * f;
    res.is_finite().then_some(res)
}

struct Preamble {
    unit: f64,
    mag: f64,
    x_off_sp: f64,
    y_off_sp: f64,
}

impl SyncTex {
    /// Loads a `.synctex.gz` or `.synctex` file. Relative `Input:` paths resolve against
    /// `base_dir` (the directory TeX ran in, i.e. the project root).
    pub fn load(synctex_path: &Path, base_dir: &Path) -> Result<SyncTex> {
        let bytes = std::fs::read(synctex_path)
            .with_context(|| format!("reading {}", synctex_path.display()))?;
        Self::from_bytes(&bytes, base_dir)
    }

    /// Parses SyncTeX data (gzip-compressed or plain) from memory.
    pub fn from_bytes(bytes: &[u8], base_dir: &Path) -> Result<SyncTex> {
        const MAX_SYNCTEX_BYTES: u64 = 128 * 1024 * 1024;
        if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
            let mut out = Vec::with_capacity(bytes.len().saturating_mul(5).min(4 * 1024 * 1024));
            let res = GzDecoder::new(bytes).take(MAX_SYNCTEX_BYTES + 1).read_to_end(&mut out);
            if out.len() as u64 > MAX_SYNCTEX_BYTES {
                bail!("synctex.gz exceeds {} MiB uncompressed limit", MAX_SYNCTEX_BYTES / (1024 * 1024));
            }
            if let Err(e) = res {
                // A truncated file (e.g. compilation still running): use what was decoded.
                if out.is_empty() {
                    return Err(e).context("decompressing synctex.gz");
                }
            }
            Self::parse(&out, base_dir)
        } else {
            Self::parse(bytes, base_dir)
        }
    }

    fn parse(data: &[u8], base_dir: &Path) -> Result<SyncTex> {
        let base = pathutil::abs_dir(base_dir);
        let mut st = SyncTex {
            inputs: HashMap::new(),
            pages: Vec::new(),
            recs: Vec::with_capacity(data.len() / 24),
            first_child: Vec::new(),
            next_sibling: Vec::new(),
            scale: 1.0 / SP_PER_BP,
            x_off: 0.0,
            y_off: 0.0,
            base_dir: base,
        };
        let mut pre = Preamble {
            unit: 1.0,
            mag: 1000.0,
            x_off_sp: 0.0,
            y_off_sp: 0.0,
        };
        let mut saw_header = false;
        let mut in_content = false;
        let mut in_post = false;
        let mut cur_page: Option<usize> = None;
        let mut stack: Vec<u32> = Vec::with_capacity(64);
        let (mut last_h, mut last_v) = (0i32, 0i32);

        let mut pos = 0usize;
        while pos < data.len() {
            let end = data[pos..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(data.len(), |p| pos + p);
            let mut line = &data[pos..end];
            pos = end + 1;
            if let Some(stripped) = line.strip_suffix(b"\r") {
                line = stripped;
            }
            let Some(&first) = line.first() else { continue };

            if in_content && !in_post {
                match first {
                    b'(' | b'[' | b'v' | b'h' | b'x' | b'k' | b'g' | b'$' | b'r' => {
                        if cur_page.is_none() {
                            continue;
                        }
                        let kind = match first {
                            b'(' => Kind::HBox,
                            b'[' => Kind::VBox,
                            b'v' => Kind::VoidV,
                            b'h' => Kind::VoidH,
                            b'x' => Kind::Char,
                            b'k' => Kind::Kern,
                            b'g' => Kind::Glue,
                            b'$' => Kind::Math,
                            _ => Kind::Rule,
                        };
                        let parent = stack.last().copied().unwrap_or(NO_PARENT);
                        if let Some(rec) =
                            parse_record(&line[1..], kind, parent, &mut last_h, &mut last_v)
                        {
                            let idx = st.recs.len() as u32;
                            st.recs.push(rec);
                            if matches!(kind, Kind::HBox | Kind::VBox) {
                                stack.push(idx);
                            }
                        } else if matches!(kind, Kind::HBox | Kind::VBox) {
                            // keep the box structure balanced even for unparsable lines
                            stack.push(parent);
                        }
                        continue;
                    }
                    b')' | b']' => {
                        stack.pop();
                        continue;
                    }
                    b'{' => {
                        let n = Cur::new(&line[1..]).int().unwrap_or(0).max(0) as u32;
                        if let Some(p) = cur_page.take() {
                            st.pages[p].end = st.recs.len();
                        }
                        st.pages.push(Page {
                            number: n,
                            start: st.recs.len(),
                            end: st.recs.len(),
                            top_boxes: Vec::new(),
                        });
                        cur_page = Some(st.pages.len() - 1);
                        stack.clear();
                        continue;
                    }
                    b'}' => {
                        if let Some(p) = cur_page.take() {
                            st.pages[p].end = st.recs.len();
                        }
                        stack.clear();
                        continue;
                    }
                    b'!' | b'<' | b'>' | b'f' => continue,
                    _ => {}
                }
            }

            // keyword lines
            let Ok(text) = std::str::from_utf8(line) else {
                // Input paths may be in a legacy encoding.
                if line.starts_with(b"Input:") {
                    let lossy = String::from_utf8_lossy(line).into_owned();
                    st.add_input(&lossy);
                }
                continue;
            };
            if let Some(rest) = text.strip_prefix("SyncTeX Version:") {
                let _ = rest;
                saw_header = true;
            } else if text.starts_with("Input:") {
                st.add_input(text);
            } else if text == "Content:" {
                in_content = true;
            } else if text == "Postamble:" {
                if let Some(p) = cur_page.take() {
                    st.pages[p].end = st.recs.len();
                }
                in_post = true;
            } else if let Some(v) = text.strip_prefix("Magnification:") {
                if let Ok(m) = v.trim().parse::<f64>() {
                    if m > 0.0 && m.is_finite() {
                        pre.mag = m;
                    }
                }
            } else if let Some(v) = text.strip_prefix("Unit:") {
                if let Ok(u) = v.trim().parse::<f64>() {
                    if u > 0.0 && u.is_finite() {
                        pre.unit = u;
                    }
                }
            } else if let Some(v) = text.strip_prefix("X Offset:") {
                if let Some(d) = parse_dim_sp(v) {
                    pre.x_off_sp = d;
                }
            } else if let Some(v) = text.strip_prefix("Y Offset:") {
                if let Some(d) = parse_dim_sp(v) {
                    pre.y_off_sp = d;
                }
            }
        }
        if let Some(p) = cur_page.take() {
            st.pages[p].end = st.recs.len();
        }
        if !saw_header && st.pages.is_empty() && st.inputs.is_empty() {
            bail!("not a SyncTeX file");
        }
        let f = pre.mag / 1000.0 / SP_PER_BP;
        let scale = pre.unit * f;
        if !scale.is_finite() || scale <= 0.0 {
            bail!("invalid SyncTeX scale");
        }
        let x_off = pre.x_off_sp * f;
        let y_off = pre.y_off_sp * f;
        st.scale = scale;
        st.x_off = if x_off.is_finite() { x_off } else { 0.0 };
        st.y_off = if y_off.is_finite() { y_off } else { 0.0 };
        st.build_child_index();
        Ok(st)
    }

    /// Builds `first_child` / `next_sibling` chains (preserving ascending index order) and
    /// per-page `top_boxes` in a single linear pass so tree lookups run in O(degree).
    fn build_child_index(&mut self) {
        let n = self.recs.len();
        self.first_child = vec![NO_PARENT; n];
        self.next_sibling = vec![NO_PARENT; n];
        let mut last_child = vec![NO_PARENT; n];
        for pg in &mut self.pages {
            let end = pg.end.min(n);
            for i in pg.start..end {
                let r = &self.recs[i];
                let idx = i as u32;
                if r.parent == NO_PARENT {
                    if matches!(r.kind, Kind::HBox | Kind::VBox | Kind::VoidH | Kind::VoidV) {
                        pg.top_boxes.push(idx);
                    }
                } else {
                    let p = r.parent as usize;
                    if p < n {
                        let tail = last_child[p];
                        if tail == NO_PARENT {
                            self.first_child[p] = idx;
                        } else {
                            self.next_sibling[tail as usize] = idx;
                        }
                        last_child[p] = idx;
                    }
                }
            }
        }
    }

    #[inline]
    fn children_of(&self, parent: usize) -> ChildIter<'_> {
        ChildIter {
            cur: self.first_child.get(parent).copied().unwrap_or(NO_PARENT),
            next_sibling: &self.next_sibling,
        }
    }

    fn add_input(&mut self, text: &str) {
        let rest = &text["Input:".len()..];
        let Some((tag, path)) = rest.split_once(':') else {
            return;
        };
        let Ok(tag) = tag.trim().parse::<u32>() else {
            return;
        };
        let path = path.trim_end();
        if path.is_empty() {
            return;
        }
        let abs = pathutil::absolutize(path, &self.base_dir);
        let key = pathutil::key(&abs);
        self.inputs.insert(tag, Input { path: abs, key });
    }

    /// Number of pages recorded.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Absolute, normalized paths of all input files.
    pub fn input_files(&self) -> Vec<PathBuf> {
        let mut v: Vec<&str> = self.inputs.values().map(|i| i.path.as_str()).collect();
        v.sort_unstable();
        v.dedup();
        v.into_iter().map(PathBuf::from).collect()
    }

    fn rect_of(&self, r: &Rec, page: u32) -> PdfRect {
        let (x0, x1) = span(r.h, r.w);
        let ya = f64::from(r.v) - f64::from(r.ht);
        let yb = f64::from(r.v) + f64::from(r.dp);
        let (y0, y1) = (ya.min(yb), ya.max(yb));
        PdfRect {
            page,
            x: x0 * self.scale + self.x_off,
            y: y0 * self.scale + self.y_off,
            w: (x1 - x0) * self.scale,
            h: (y1 - y0) * self.scale,
        }
    }

    /// Tags of all `Input:` records matching `file`.
    fn tags_for(&self, file: &Path) -> Vec<u32> {
        let raw = file.to_string_lossy();
        let abs = pathutil::absolutize(&raw, &self.base_dir);
        let k = pathutil::key(&abs);
        let mut keys = vec![k.clone()];
        if !k.rsplit('/').next().unwrap_or("").contains('.') {
            keys.push(format!("{k}.tex"));
        }
        let exact: Vec<u32> = self
            .inputs
            .iter()
            .filter(|(_, i)| keys.contains(&i.key))
            .map(|(t, _)| *t)
            .collect();
        if !exact.is_empty() {
            return exact;
        }
        // Fallback: match by trailing path components (e.g. the synctex was produced in another
        // folder); accept only if it identifies a single file.
        for n in [3usize, 2, 1] {
            for key in &keys {
                let comps: Vec<&str> = key.rsplit('/').take(n).collect();
                if comps.len() < n {
                    continue;
                }
                let suffix: String = comps.iter().rev().copied().collect::<Vec<_>>().join("/");
                let suffix_slash = format!("/{suffix}");
                let hits: Vec<(&u32, &Input)> = self
                    .inputs
                    .iter()
                    .filter(|(_, i)| i.key.ends_with(&suffix_slash) || i.key == suffix)
                    .collect();
                let mut paths: Vec<&str> = hits.iter().map(|(_, i)| i.key.as_str()).collect();
                paths.sort_unstable();
                paths.dedup();
                if paths.len() == 1 {
                    return hits.into_iter().map(|(t, _)| *t).collect();
                }
            }
        }
        Vec::new()
    }

    /// The record whose rectangle represents record `i`: itself for horizontal boxes, the
    /// enclosing horizontal box for point records, `None` otherwise.
    fn rect_source(&self, i: usize) -> Option<usize> {
        let r = self.recs.get(i)?;
        match r.kind {
            Kind::HBox | Kind::VoidH => Some(i),
            Kind::Char | Kind::Kern | Kind::Glue | Kind::Math | Kind::Rule => {
                let p = r.parent as usize;
                match self.recs.get(p) {
                    Some(pr) if r.parent != NO_PARENT && pr.kind.is_hbox() => Some(p),
                    _ if r.kind == Kind::Rule => Some(i),
                    _ => None,
                }
            }
            Kind::VBox | Kind::VoidV => None,
        }
    }

    /// Forward search: rectangles for `line` of `file` on the first page that has matches.
    /// Uses the exact line if it produced output, else the nearest following line, else the
    /// nearest preceding line of the same file.
    pub fn forward(&self, file: &Path, line: u32) -> Vec<PdfRect> {
        let tags = self.tags_for(file);
        if tags.is_empty() {
            return Vec::new();
        }
        let has_tag = |t: u32| tags.contains(&t);
        // pick the target line among records that can produce a rectangle
        let pick = |usable: &dyn Fn(usize) -> bool| -> Option<u32> {
            let mut exact = false;
            let mut next: Option<u32> = None;
            let mut prev: Option<u32> = None;
            for (i, r) in self.recs.iter().enumerate() {
                if r.line == 0 || !has_tag(r.tag) || !usable(i) {
                    continue;
                }
                if r.line == line {
                    exact = true;
                    break;
                } else if r.line > line {
                    next = Some(next.map_or(r.line, |n| n.min(r.line)));
                } else {
                    prev = Some(prev.map_or(r.line, |p| p.max(r.line)));
                }
            }
            if exact {
                Some(line)
            } else {
                next.or(prev)
            }
        };
        // Character records ('x') are used only when nothing else matches: LuaTeX sometimes
        // tags them with an unrelated line.
        for allow_char in [false, true] {
            let usable = |i: usize| {
                let r = &self.recs[i];
                if !allow_char && r.kind == Kind::Char {
                    return false;
                }
                if r.kind.is_hbox() {
                    if let Some(t) = self.majority_child_tag(i) {
                        if t != r.tag {
                            return false;
                        }
                    }
                }
                match self.rect_source(i) {
                    Some(s) => {
                        let sr = &self.recs[s];
                        sr.w != 0 || sr.ht != 0 || sr.dp != 0
                    }
                    None => false,
                }
            };
            let Some(target) = pick(&usable) else {
                continue;
            };
            let mut shipout_fallback: Option<Vec<PdfRect>> = None;
            for page in &self.pages {
                let range = page.start..page.end.min(self.recs.len());
                // A page whose top-level box is tagged with the target line was merely *shipped out*
                // by it (e.g. `\chapter` flushing the previous chapter's last page). Prefer a later
                // page where the line actually produced content.
                let shipped_by_target = page.top_boxes.iter().any(|&i| {
                    let r = &self.recs[i as usize];
                    r.kind.is_vbox() && r.line == target && has_tag(r.tag)
                });
                // rect source → whether the box itself carries the target line
                let mut srcs: Vec<(usize, bool)> = Vec::new();
                for i in range.clone() {
                    let r = &self.recs[i];
                    if r.line == target && has_tag(r.tag) && (allow_char || r.kind != Kind::Char) {
                        // A box tagged with this line whose contents come from another file got a
                        // stale tag at \shipout (e.g. the previous chapter's last page tagged with
                        // the next \chapter line) — skip it.
                        if r.kind.is_hbox() {
                            if let Some(t) = self.majority_child_tag(i) {
                                if t != r.tag {
                                    continue;
                                }
                            }
                        }
                        if let Some(s) = self.rect_source(i) {
                            srcs.push((s, s == i));
                        }
                    }
                }
                // Zero-size records only mark a position; ignore pages that have nothing else.
                srcs.retain(|&(s, _)| {
                    let r = &self.recs[s];
                    r.w != 0 || r.ht != 0 || r.dp != 0
                });
                if !srcs.is_empty() {
                    srcs.sort_unstable_by_key(|&(s, own)| (s, !own));
                    srcs.dedup_by_key(|&mut (s, _)| s);
                    let rects = srcs
                        .iter()
                        .map(|&(s, own)| {
                            let full = self.rect_of(&self.recs[s], page.number);
                            if own {
                                full
                            } else {
                                self.narrow_to_line(s, target, &tags, full)
                            }
                        })
                        .collect();
                    if shipped_by_target {
                        if shipout_fallback.is_none() {
                            shipout_fallback = Some(merge_rects(rects));
                        }
                        continue;
                    }
                    return merge_rects(rects);
                }
            }
            if let Some(r) = shipout_fallback {
                return r;
            }
        }
        // last resort: vertical boxes
        let vboxes = |i: usize| self.recs[i].kind.is_vbox();
        if let Some(target) = pick(&vboxes) {
            for page in &self.pages {
                let rects: Vec<PdfRect> = (page.start..page.end.min(self.recs.len()))
                    .filter(|&i| {
                        let r = &self.recs[i];
                        r.kind.is_vbox() && r.line == target && has_tag(r.tag)
                    })
                    .map(|i| self.rect_of(&self.recs[i], page.number))
                    .collect();
                if !rects.is_empty() {
                    return merge_rects(rects);
                }
            }
        }
        Vec::new()
    }

    /// Restricts the line box `hbox` horizontally to the part produced by `line`: from the record
    /// preceding the line's first record to the record following its last one (box edges when
    /// there is none). The vertical extent stays that of the line box.
    fn narrow_to_line(
        &self,
        hbox: usize,
        line: u32,
        tags: &[u32],
        full: PdfRect,
    ) -> PdfRect {
        let children: Vec<usize> = self.children_of(hbox).collect();
        let is_target = |i: usize| self.recs[i].line == line && tags.contains(&self.recs[i].tag);
        let (Some(first), Some(last)) = (
            children.iter().position(|&i| is_target(i)),
            children.iter().rposition(|&i| is_target(i)),
        ) else {
            return full;
        };
        let x0 = if first == 0 {
            None
        } else {
            Some(self.recs[children[first - 1]].h)
        };
        let x1 = children.get(last + 1).map(|&i| self.recs[i].h);
        let to_bp = |v: i32| f64::from(v) * self.scale + self.x_off;
        let left = x0.map_or(full.x, to_bp).clamp(full.x, full.x + full.w);
        let right = x1
            .map_or(full.x + full.w, to_bp)
            .clamp(full.x, full.x + full.w);
        if right - left < 2.0 {
            return full;
        }
        PdfRect {
            x: left,
            w: right - left,
            ..full
        }
    }

    fn location(&self, r: &Rec) -> Option<SourceLocation> {
        if r.line == 0 {
            return None;
        }
        let input = self.inputs.get(&r.tag)?;
        Some(SourceLocation {
            file: PathBuf::from(&input.path),
            line: r.line,
            column: if r.col >= 0 { Some(r.col as u32) } else { None },
        })
    }

    /// Inverse search: the source location for point `(x, y)` (big points, top-left origin) on
    /// `page`. Uses the smallest horizontal box containing the point (refined to the closest
    /// record inside it), else the nearest record on the page.
    /// The file (tag) most of a box's direct non-box records come from, if it has any.
    fn majority_child_tag(&self, b: usize) -> Option<u32> {
        let mut counts: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
        for i in self.children_of(b) {
            let r = &self.recs[i];
            if !matches!(r.kind, Kind::HBox | Kind::VBox | Kind::VoidH | Kind::VoidV)
                && r.line != 0
                && !self.is_generated(r.tag)
            {
                *counts.entry(r.tag).or_default() += 1;
            }
        }
        counts.into_iter().max_by_key(|(t, n)| (*n, std::cmp::Reverse(*t))).map(|(t, _)| t)
    }

    /// Auxiliary files written by LaTeX itself (.toc/.lof/.lot/.aux/.bbl…): never a useful jump target.
    fn is_generated(&self, tag: u32) -> bool {
        self.inputs
            .get(&tag)
            .and_then(|i| i.path.rsplit('.').next())
            .map(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "toc" | "lof" | "lot" | "aux" | "bbl" | "ind" | "gls" | "glo" | "nls" | "out" | "nav" | "snm" | "loa" | "lol"
                )
            })
            .unwrap_or(false)
    }

    /// Debug dump of the box records on a page (bp, top-left origin): kind, tag, line, rect, parent.
    #[doc(hidden)]
    pub fn debug_page(&self, page: u32) -> String {
        let Some(pg) = self.pages.iter().find(|p| p.number == page) else { return String::new() };
        let mut s = String::new();
        for i in pg.start..pg.end.min(self.recs.len()) {
            let r = &self.recs[i];
            if !matches!(r.kind, Kind::HBox | Kind::VBox | Kind::VoidH | Kind::VoidV) {
                continue;
            }
            let bp = |v: f64| v * self.scale;
            s.push_str(&format!(
                "#{i} {:?} tag{} l{} x{:.0} y{:.0}..{:.0} w{:.0} parent {}\n",
                r.kind,
                r.tag,
                r.line,
                bp(f64::from(r.h)) + self.x_off,
                bp(f64::from(r.v) - f64::from(r.ht)) + self.y_off,
                bp(f64::from(r.v) + f64::from(r.dp)) + self.y_off,
                bp(f64::from(r.w)),
                if r.parent == NO_PARENT { -1 } else { r.parent as i64 }
            ));
        }
        s
    }

    pub fn inverse(&self, page: u32, x: f64, y: f64) -> Option<SourceLocation> {
        if !x.is_finite() || !y.is_finite() || self.scale <= 0.0 {
            return None;
        }
        let pg = self.pages.iter().find(|p| p.number == page)?;
        let range = pg.start..pg.end.min(self.recs.len());
        // point in synctex units
        let px = (x - self.x_off) / self.scale;
        let py = (y - self.y_off) / self.scale;

        let is_box = |k: Kind| matches!(k, Kind::HBox | Kind::VBox | Kind::VoidH | Kind::VoidV);
        let rect = |r: &Rec| -> (f64, f64, f64, f64) {
            let (x0, x1) = span(r.h, r.w);
            let a = f64::from(r.v) - f64::from(r.ht);
            let b = f64::from(r.v) + f64::from(r.dp);
            (x0, x1, a.min(b), a.max(b))
        };
        let dist = |r: &Rec| -> (f64, f64) {
            let (x0, x1, y0, y1) = rect(r);
            let dx = if px < x0 { x0 - px } else if px > x1 { px - x1 } else { 0.0 };
            let dy = if py < y0 { y0 - py } else if py > y1 { py - y1 } else { 0.0 };
            (dx, dy)
        };

        // Like TeX Live's synctex: start at the page's top-level boxes and repeatedly descend into the
        // child box nearest to the point (vertical distance dominates). This avoids answering with a
        // page-level container (tagged with whatever line triggered \shipout, e.g. a later \chapter)
        // when the click falls between two lines of text.
        // Rules: always enter a child box that contains the point (smallest first); only inside a
        // vertical list (or at page level) jump to the *nearest* child box — that is the "click
        // between two lines" case. Never leave a text line sideways into an unrelated small box.
        let mut cur = NO_PARENT;
        let mut leaf: Option<usize> = None;
        for _depth in 0..64 {
            let cur_vertical = cur == NO_PARENT || self.recs[cur as usize].kind.is_vbox();
            let mut best: Option<(usize, f64, f64)> = None;
            let mut eval_child = |i: usize| {
                let r = &self.recs[i];
                if !is_box(r.kind) {
                    return;
                }
                let (dx, dy) = dist(r);
                let score = dy + 0.25 * dx;
                if score > 1e-6 && !cur_vertical {
                    return;
                }
                let (x0, x1, y0, y1) = rect(r);
                let area = (x1 - x0) * (y1 - y0);
                let better = match best {
                    None => true,
                    Some((_, s, a)) => score < s - 1e-6 || ((score - s).abs() <= 1e-6 && area < a),
                };
                if better {
                    best = Some((i, score, area));
                }
            };
            if cur == NO_PARENT {
                for &i in &pg.top_boxes {
                    eval_child(i as usize);
                }
            } else {
                for i in self.children_of(cur as usize) {
                    eval_child(i);
                }
            }
            match best {
                Some((i, _, _)) => {
                    leaf = Some(i);
                    cur = i as u32;
                }
                None => break,
            }
        }

        // Precise path for every engine: the smallest *line-sized* hbox that contains the point.
        // Page-level containers are excluded by the size limit, so they can only be reached
        // through the descent above (the click-between-lines case).
        let line_limit = 40.0 / self.scale.max(1e-9); // 40 bp in synctex units
        let mut small: Option<(usize, f64)> = None;
        for i in range.clone() {
            let r = &self.recs[i];
            if !r.kind.is_hbox() {
                continue;
            }
            let (x0, x1, y0, y1) = rect(r);
            if px >= x0 && px <= x1 && py >= y0 && py <= y1 && (y1 - y0) <= line_limit {
                let area = (x1 - x0) * (y1 - y0);
                if small.is_none_or(|(_, a)| area <= a) {
                    small = Some((i, area));
                }
            }
        }
        if let Some(b) = small.map(|(i, _)| i).or(leaf) {
            // Refine with the closest direct non-box child record that carries a line number.
            // Records from the same file as the line box are preferred; records inserted by a later
            // \shipout (tagged e.g. with the next chapter's \chapter line) are only a last resort.
            // Box tags themselves can be stale, so use the file most of the box's records come from.
            let mut counts: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
            for i in self.children_of(b) {
                let r = &self.recs[i];
                if !is_box(r.kind) && r.line != 0 && self.inputs.contains_key(&r.tag) && !self.is_generated(r.tag) {
                    *counts.entry(r.tag).or_default() += 1;
                }
            }
            let box_tag = counts.iter().max_by_key(|(t, n)| (**n, std::cmp::Reverse(**t))).map(|(t, _)| *t).unwrap_or(self.recs[b].tag);
            let same_file_child = !counts.is_empty();
            let mut child: Option<(usize, f64)> = None;
            for i in self.children_of(b) {
                let r = &self.recs[i];
                if is_box(r.kind) || r.line == 0 || !self.inputs.contains_key(&r.tag) {
                    continue;
                }
                if same_file_child && r.tag != box_tag {
                    continue;
                }
                if self.is_generated(r.tag) {
                    continue;
                }
                let (x0, x1) = if r.kind == Kind::Rule { span(r.h, r.w) } else { (f64::from(r.h), f64::from(r.h)) };
                let d = if px < x0 {
                    x0 - px
                } else if px > x1 {
                    // records to the left of the point are preferred slightly
                    (px - x1) * 0.5
                } else {
                    0.0
                };
                // character records only as a last resort (unreliable line numbers in LuaTeX)
                let d = if r.kind == Kind::Char { d + 1.0e9 } else { d };
                if child.is_none_or(|(_, cd)| d < cd) {
                    child = Some((i, d));
                }
            }
            if let Some((c, _)) = child {
                if let Some(loc) = self.location(&self.recs[c]) {
                    return Some(loc);
                }
            }
            // Otherwise the leaf box itself, or its nearest ancestor with a usable location.
            let mut i = b;
            loop {
                let r = &self.recs[i];
                if self.inputs.contains_key(&r.tag) && !self.is_generated(r.tag) {
                    if let Some(loc) = self.location(r) {
                        return Some(loc);
                    }
                }
                if r.parent == NO_PARENT {
                    break;
                }
                i = r.parent as usize;
            }
        }

        // Fallback: nearest record on the page.
        let mut near: Option<(usize, f64)> = None;
        for i in range {
            let r = &self.recs[i];
            if r.line == 0 || !self.inputs.contains_key(&r.tag) || self.is_generated(r.tag) {
                continue;
            }
            let d = if is_box(r.kind) || r.kind == Kind::Rule {
                let (dx, dy) = dist(r);
                let penalty = if r.kind.is_vbox() { 1.5 } else { 1.0 };
                (dx * dx + dy * dy).sqrt() * penalty + if r.kind.is_vbox() { 1.0 } else { 0.0 }
            } else {
                let dx = f64::from(r.h) - px;
                let dy = f64::from(r.v) - py;
                (dx * dx + dy * dy).sqrt()
            };
            if near.is_none_or(|(_, nd)| d < nd) {
                near = Some((i, d));
            }
        }
        near.and_then(|(i, _)| self.location(&self.recs[i]))
    }
}

fn span
(h: i32, w: i32) -> (f64, f64) {
    let a = f64::from(h);
    let b = f64::from(h) + f64::from(w);
    (a.min(b), a.max(b))
}

/// Parses `tag,line(,col):h,v(:W,H,D)` (after the record type character).
fn parse_record(
    s: &[u8],
    kind: Kind,
    parent: u32,
    last_h: &mut i32,
    last_v: &mut i32,
) -> Option<Rec> {
    let mut c = Cur::new(s);
    let tag = c.int()?;
    if !c.eat(b',') {
        return None;
    }
    let line = c.int()?;
    let mut col = -1i64;
    if c.eat(b',') {
        col = c.int()?;
    }
    if !c.eat(b':') {
        return None;
    }
    let h = c.int_or_same(*last_h)?;
    if !c.eat(b',') {
        return None;
    }
    let v = c.int_or_same(*last_v)?;
    *last_h = h;
    *last_v = v;
    let (mut w, mut ht, mut dp) = (0i32, 0i32, 0i32);
    if c.eat(b':') {
        w = c.int().map(clamp_i32).unwrap_or(0);
        if c.eat(b',') {
            ht = c.int().map(clamp_i32).unwrap_or(0);
            if c.eat(b',') {
                dp = c.int().map(clamp_i32).unwrap_or(0);
            }
        }
    }
    Some(Rec {
        kind,
        tag: u32::try_from(tag).ok()?,
        line: u32::try_from(line.max(0)).unwrap_or(0),
        col: clamp_i32(col),
        h,
        v,
        w,
        ht,
        dp,
        parent,
    })
}

/// Merges rectangles that lie on the same visual line (vertical overlap of at least half of the
/// smaller height, or identical baselines) into their union, and sorts the result top to bottom.
fn merge_rects(mut rects: Vec<PdfRect>) -> Vec<PdfRect> {
    rects.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut out: Vec<PdfRect> = Vec::with_capacity(rects.len());
    for r in rects {
        if let Some(last) = out.last_mut() {
            let top = last.y.max(r.y);
            let bottom = (last.y + last.h).min(r.y + r.h);
            let overlap = bottom - top;
            let min_h = last.h.min(r.h);
            let same_line =
                (min_h <= 0.0 && overlap >= 0.0) || (min_h > 0.0 && overlap >= 0.5 * min_h);
            if same_line {
                let x0 = last.x.min(r.x);
                let y0 = last.y.min(r.y);
                let x1 = (last.x + last.w).max(r.x + r.w);
                let y1 = (last.y + last.h).max(r.y + r.h);
                *last = PdfRect {
                    page: last.page,
                    x: x0,
                    y: y0,
                    w: x1 - x0,
                    h: y1 - y0,
                };
                continue;
            }
        }
        out.push(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(base: &str) -> String {
        // 1 bp = 65781.76 sp; values chosen so that the text line is at y ≈ 100bp
        format!(
            "SyncTeX Version:1\nInput:1:{base}/main.tex\nInput:2:./chapters/c1.tex\nOutput:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n!100\n{{1\n[1,1:4736286,6578176:30000000,40000000,0\n(1,3:4736286,6578176:20000000,655360,0\ng1,3:5000000,6578176\nk1,4:9000000,6578176:10000\n)\n(2,10:4736286,7578176:20000000,655360,100000\ng2,10:6000000,7578176\nk2,11:20000000,7578176:1000\n)\nh2,12:4736286,8578176:1000,1000,0\n]\n}}1\n{{2\n[1,20:4736286,6578176:30000000,40000000,0\n(1,20:4736286,6578176:20000000,655360,0\n)\n]\n}}2\nPostamble:\nCount:12\n!999\nPost scriptum:\n"
        )
    }

    fn base() -> String {
        if cfg!(windows) {
            "D:/proj".into()
        } else {
            "/proj".into()
        }
    }

    #[test]
    fn parse_and_forward() {
        let b = base();
        let st = SyncTex::from_bytes(sample(&b).as_bytes(), Path::new(&b)).expect("parse");
        assert_eq!(st.page_count(), 2);
        let r = st.forward(Path::new(&format!("{b}/main.tex")), 3);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].page, 1);
        assert!((r[0].x - 72.0).abs() < 0.01, "{r:?}");
        assert!(
            (r[0].y - (100.0 - 655360.0 / SP_PER_BP)).abs() < 0.01,
            "{r:?}"
        );
        // relative path, missing line → next line (10 in c1 is first line >= 5)
        let r2 = st.forward(Path::new("chapters/c1.tex"), 5);
        assert_eq!(r2.len(), 1);
        // line beyond end → previous line
        let r3 = st.forward(Path::new("./main.tex"), 100);
        assert_eq!(r3[0].page, 2);
        if cfg!(windows) {
            let r4 = st.forward(Path::new("D:\\PROJ\\Chapters\\C1.tex"), 10);
            assert!(!r4.is_empty());
        }
    }

    #[test]
    fn inverse_roundtrip() {
        let b = base();
        let st = SyncTex::from_bytes(sample(&b).as_bytes(), Path::new(&b)).expect("parse");
        let r = st.forward(Path::new("chapters/c1.tex"), 10);
        let loc = st
            .inverse(1, r[0].x + 1.0, r[0].y + r[0].h / 2.0)
            .expect("inverse");
        assert_eq!(loc.line, 10);
        assert!(loc.file.to_string_lossy().ends_with("chapters/c1.tex"));
        // far away point → nearest record
        assert!(st.inverse(1, 500.0, 700.0).is_some());
        assert!(st.inverse(9, 1.0, 1.0).is_none());
    }

    #[test]
    fn garbage_is_rejected_or_harmless() {
        assert!(SyncTex::from_bytes(b"hello world", Path::new(".")).is_err());
        let st = SyncTex::from_bytes(
            b"SyncTeX Version:1\nContent:\n{1\n(((\n)x,,:\n}1\n",
            Path::new("."),
        )
        .expect("ok");
        assert!(st.forward(Path::new("main.tex"), 1).is_empty());
    }

    #[test]
    fn handles_i32_min_dimensions_and_non_finite_scale_safely() {
        // i32::MIN height/depth must not panic in debug mode when computing rect extents.
        let s = "SyncTeX Version:1\nInput:1:/proj/main.tex\nMagnification:1000\nUnit:1\nContent:\n{1\n[1,1:0,0:0,-2147483648,-2147483648\n]\n}1\n";
        let st = SyncTex::from_bytes(s.as_bytes(), Path::new("/proj")).expect("parse");
        let _ = st.forward(Path::new("/proj/main.tex"), 1);

        // Non-finite scale must be rejected gracefully instead of producing NaN/Inf coords.
        let bad_mag = "SyncTeX Version:1\nInput:1:/proj/main.tex\nMagnification:1e308\nUnit:1e308\nContent:\n{1\n}1\n";
        assert!(SyncTex::from_bytes(bad_mag.as_bytes(), Path::new("/proj")).is_err());
    }

    #[test]
    fn forward_skips_zero_size_records_in_favor_of_visible_line() {
        let b = base();
        let s = format!(
            "SyncTeX Version:1\nInput:1:{b}/main.tex\nMagnification:1000\nUnit:1\nContent:\n{{1\n\
            (1,5:4736286,6578176:0,0,0\n)\n\
            (1,6:4736286,7000000:6553600,655360,131072\n)\n\
            }}1\nPostamble:\n"
        );
        let st = SyncTex::from_bytes(s.as_bytes(), Path::new(&b)).expect("parse");
        let rects = st.forward(Path::new("main.tex"), 5);
        assert_eq!(rects.len(), 1);
        assert!(rects[0].w > 0.0 && rects[0].h > 0.0, "{rects:?}");
    }
}
