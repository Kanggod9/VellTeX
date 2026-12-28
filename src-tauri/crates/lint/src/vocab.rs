//! Vocabulary on top of harper's curated dictionary:
//!
//! * the bundled word lists in `data/` (science, names, abbreviations and units), merged into the
//!   dictionary harper checks against, so harper neither flags those words nor suggests splitting
//!   them (`waveguide` → `wave guide`);
//! * rules that accept regular forms of known words that the dictionary lacks: plurals, `-ly`
//!   adverbs, common prefixes (`non`, `multi`, `nano`, ...), compounds of two nouns
//!   (`wavevector`) and British/American spelling variants;
//! * [`WordSet`]s for the user's and the project's dictionaries, and the words of bibliographies
//!   ([`bibliography_words`]: names and title words of the works a project cites).

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use harper_core::spell::{Dictionary, FstDictionary, MergedDictionary};
use harper_core::{CharString, Dialect, DictWordMetadata};

const LISTS: [&str; 3] = [
    include_str!("../data/science.txt"),
    include_str!("../data/names.txt"),
    include_str!("../data/abbreviations.txt"),
];

/// Every word of the bundled lists, with `word/s` expanded to the word and its plural.
pub(crate) fn bundled_words() -> Vec<String> {
    let mut out = Vec::new();
    for list in LISTS {
        for line in list.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            for token in line.split_whitespace() {
                match token.strip_suffix("/s") {
                    Some(word) => {
                        out.push(plural(word));
                        out.push(word.to_string());
                    }
                    None => out.push(token.to_string()),
                }
            }
        }
    }
    out
}

/// The regular English plural of `word`.
pub(crate) fn plural(word: &str) -> String {
    let lower = word.to_lowercase();
    if ["s", "x", "z", "ch", "sh"].iter().any(|e| lower.ends_with(e)) {
        return format!("{word}es");
    }
    let mut rev = lower.chars().rev();
    if rev.next() == Some('y') && rev.next().is_some_and(|c| !"aeiou".contains(c)) {
        return format!("{}ies", &word[..word.len() - 1]);
    }
    format!("{word}s")
}

/// Whether `word` is in the bundled lists with exactly this spelling and capitalization.
pub(crate) fn is_bundled(word: &str) -> bool {
    static SET: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
    SET.get_or_init(|| bundled_words().into_iter().collect()).contains(word)
}

/// harper's curated dictionary plus the bundled word lists.
pub(crate) fn dictionary() -> Arc<MergedDictionary> {
    let words: Vec<(CharString, DictWordMetadata)> = bundled_words()
        .iter()
        .map(|w| (w.chars().collect(), DictWordMetadata::default()))
        .collect();
    let mut merged = MergedDictionary::new();
    merged.add_dictionary(FstDictionary::curated());
    merged.add_dictionary(Arc::new(FstDictionary::new(words)));
    Arc::new(merged)
}

/// A set of words that are accepted as spelled: the user's or a project's dictionary, or the
/// words of a project's bibliography. A word matches an entry exactly or case-insensitively.
#[derive(Debug, Default, Clone)]
pub struct WordSet {
    exact: HashSet<String>,
    lower: HashSet<String>,
}

impl WordSet {
    /// Builds a set from words (surrounding whitespace is ignored, empty entries are skipped).
    pub fn new<I, S>(words: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut set = WordSet::default();
        for w in words {
            let w = w.as_ref().trim();
            if !w.is_empty() {
                set.lower.insert(w.to_lowercase());
                set.exact.insert(w.to_string());
            }
        }
        set
    }

    /// Whether `word` is in the set (exactly or ignoring case).
    pub fn contains(&self, word: &str) -> bool {
        !self.exact.is_empty() && (self.exact.contains(word) || self.lower.contains(&word.to_lowercase()))
    }

    /// Number of distinct entries.
    pub fn len(&self) -> usize {
        self.exact.len()
    }

    /// Whether the set has no entries.
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty()
    }
}

/// Prefixes that form new words from known ones (`nonzero`, `multimode`, `renormalize`, ...).
const PREFIXES: &[&str] = &[
    "anti", "antiferro", "atto", "auto", "bi", "bio", "chemo", "co", "counter", "cross", "cyber", "de",
    "dis", "electro", "extra", "femto", "ferro", "geo", "giga", "hemi", "hetero", "homo", "hydro",
    "hyper", "infra", "inter", "intra", "iso", "kilo", "macro", "magneto", "mega", "meso", "meta",
    "micro", "mid", "milli", "mis", "mono", "multi", "nano", "neuro", "non", "omni", "opto", "out",
    "over", "para", "peri", "photo", "pico", "piezo", "poly", "post", "pre", "proto", "pseudo", "psycho",
    "quasi", "radio", "re", "self", "semi", "socio", "spectro", "sub", "super", "supra", "tele", "tera",
    "thermo", "trans", "tri", "ultra", "un", "under", "uni", "up",
];

/// `-ly` adverbs that are not formed by simply adding `-ly` (`truly`, `publicly`, ...): the bases
/// for which `<base>ly` / `<base>ically` is a misspelling.
const LY_EXCEPTIONS: &[&str] = &["true", "due", "whole", "public"];

/// Nouns that are uncountable in academic English too, so a plural (`informations`) is a real
/// mistake. harper's mass-noun rule also flags nouns that are countable in technical writing
/// (`excitations`, `dependences`), so its findings are kept only for these.
pub(crate) const MASS_NOUNS: &[&str] = &[
    "advice", "assistance", "baggage", "clothing", "equipment", "evidence", "feedback", "furniture",
    "guidance", "hardware", "homework", "information", "jewellery", "jewelry", "knowledge", "luggage",
    "machinery", "mail", "news", "progress", "research", "scenery", "software", "traffic", "weather",
    "wildlife",
];

/// Decides whether a word that harper flags is in fact a regular form of a known word.
pub(crate) struct WordCheck<'a> {
    pub dict: &'a MergedDictionary,
    pub dialect: Dialect,
    /// Accept every English spelling variant (US and UK), not only the chosen dialect's.
    pub any_dialect: bool,
    /// The user's and the project's dictionaries.
    pub extra: [&'a WordSet; 2],
    /// Answers of [`WordCheck::accepts`] within one lint call.
    pub memo: std::cell::RefCell<std::collections::HashMap<String, bool>>,
}

fn pos_unknown(m: &DictWordMetadata) -> bool {
    m.noun.is_none()
        && m.verb.is_none()
        && m.adjective.is_none()
        && m.adverb.is_none()
        && m.pronoun.is_none()
        && m.conjunction.is_none()
        && m.determiner.is_none()
        && !m.preposition
}

fn is_function(m: &DictWordMetadata) -> bool {
    m.determiner.is_some() || m.pronoun.is_some() || m.conjunction.is_some() || m.preposition
}

impl WordCheck<'_> {
    fn listed(&self, w: &str) -> bool {
        self.extra.iter().any(|s| s.contains(w))
    }

    /// Dictionary metadata of `w` (or of its lowercase form) when it is valid in the dialect.
    fn meta(&self, w: &str) -> Option<DictWordMetadata> {
        let found = self.dict.get_word_metadata_str(w).or_else(|| {
            let lower = w.to_lowercase();
            (lower != w).then(|| self.dict.get_word_metadata_str(&lower)).flatten()
        });
        let m: DictWordMetadata = found.map(Cow::into_owned)?;
        (self.any_dialect || m.dialects.is_dialect_enabled(self.dialect)).then_some(m)
    }

    fn known(&self, w: &str) -> bool {
        self.listed(w) || self.meta(w).is_some()
    }

    fn is_adjective_like(&self, w: &str) -> bool {
        self.listed(w) || self.meta(w).is_some_and(|m| m.adjective.is_some() || pos_unknown(&m))
    }

    /// A known word that can be part of a compound: a noun, adjective or verb (or a word of the
    /// bundled lists, which carry no part of speech), not a function word or a bare adverb.
    fn is_content_word(&self, w: &str) -> bool {
        if self.listed(w) {
            return true;
        }
        self.meta(w).is_some_and(|m| {
            !is_function(&m) && (m.noun.is_some() || m.adjective.is_some() || m.verb.is_some() || pos_unknown(&m))
        })
    }

    fn is_function_word(&self, w: &str) -> bool {
        self.meta(w).is_some_and(|m| is_function(&m))
    }

    /// Whether `-s` may be added to the known word `w`: not for nouns that are already plural
    /// (`data` → `datas`) or uncountable in academic English (`software` → `softwares`), unless
    /// they are also verbs. Technical nouns that harper tags as mass nouns (`excitation`,
    /// `dependence`) remain countable here, matching `harper:MassNouns` filtering.
    fn takes_plural(&self, w: &str) -> bool {
        match self.meta(w) {
            Some(m) => {
                let plural_only = m.noun.as_ref().is_some_and(|n| {
                    (n.is_plural == Some(true) && n.is_singular != Some(true))
                        || (n.is_mass == Some(true) && n.is_countable != Some(true) && is_true_mass_noun(w))
                });
                !plural_only || m.verb.is_some()
            }
            None => true,
        }
    }

    /// Whether the user's or the project's dictionary lists `word`.
    pub(crate) fn listed_word(&self, word: &str) -> bool {
        self.listed(word)
    }

    /// Whether `word`, which harper does not know, is listed or a regular form of a known word.
    pub(crate) fn accepts(&self, word: &str) -> bool {
        if let Some(&v) = self.memo.borrow().get(word) {
            return v;
        }
        let v = self.derive(word, 3);
        self.memo.borrow_mut().insert(word.to_string(), v);
        v
    }

    fn derive(&self, w: &str, depth: u8) -> bool {
        if self.known(w) {
            return true;
        }
        if depth == 0 || w.chars().count() < 4 {
            return false;
        }
        for (base, adverb) in inflection_bases(w) {
            let ok = if adverb {
                self.is_adjective_like(&base)
            } else {
                self.takes_plural(&base) && self.derive(&base, depth - 1)
            };
            if ok {
                return true;
            }
        }
        if (self.any_dialect || self.dialect != Dialect::American)
            && spelling_variants(w).iter().any(|v| self.derive(v, depth - 1))
        {
            return true;
        }
        let lower = w.to_lowercase();
        for p in PREFIXES {
            if lower.len() > p.len() && lower.starts_with(p) && w.is_char_boundary(p.len()) {
                let rest = w[p.len()..].trim_start_matches('-');
                // Short prefixes need a longer remainder: `colour` is not `co` + `lour`.
                let min_rest = if p.len() <= 3 { 5 } else { 3 };
                if rest.chars().count() >= min_rest && !self.is_function_word(rest) && self.derive(rest, depth - 1) {
                    return true;
                }
            }
        }
        depth == 3 && self.is_compound(w)
    }

    /// `w` is two content words of at least four letters written together (`wavevector`,
    /// `linewidths`). Shorter parts match too much by accident (`centres` is not `cent` + `res`).
    fn is_compound(&self, w: &str) -> bool {
        let idx: Vec<usize> = w.char_indices().map(|(i, _)| i).collect();
        let n = idx.len();
        if n < 8 {
            return false;
        }
        (4..=n - 4).any(|k| {
            let (a, b) = w.split_at(idx[k]);
            self.is_content_word(a)
                && (self.is_content_word(b) || inflection_bases(b).iter().any(|(base, adv)| !adv && self.is_content_word(base)))
        })
    }
}

/// Bases of `w` if it is a plural / third-person form or an `-ly` adverb. The flag marks adverbs,
/// whose base must be an adjective.
fn inflection_bases(w: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let lower = w.to_lowercase();
    // The suffixes are ASCII, so they have the same bytes at the end of `w` and of `lower`.
    let cut = |n: usize| w[..w.len() - n].to_string();
    let consonant_y = |s: &str| {
        let mut r = s.chars().rev();
        r.next() == Some('y') && r.next().is_some_and(|c| !"aeiou".contains(c))
    };
    let sibilant = |s: &str| ["s", "x", "z", "ch", "sh"].iter().any(|e| s.ends_with(e));
    if lower.ends_with("ies") && lower.len() > 4 {
        out.push((format!("{}y", cut(3)), false));
    }
    if lower.ends_with("es") && lower.len() > 4 {
        let base = &lower[..lower.len() - 2];
        if sibilant(base) || base.ends_with('o') {
            out.push((cut(2), false));
        }
    }
    if lower.ends_with('s') && !lower.ends_with("ss") && lower.len() > 3 {
        let base = &lower[..lower.len() - 1];
        // `studys`, `matrixs` are misspelled plurals.
        if !consonant_y(base) && !sibilant(base) {
            out.push((cut(1), false));
        }
    }
    if lower.ends_with("ically") && lower.len() > 8 {
        let base = format!("{}ic", cut(6));
        if !LY_EXCEPTIONS.contains(&base.to_lowercase().as_str()) {
            out.push((base, true));
        }
    }
    if lower.ends_with("ily") && lower.len() > 5 {
        out.push((format!("{}y", cut(3)), true));
    }
    if lower.ends_with("ly") && lower.len() > 6 {
        let base = cut(2);
        let lb = base.to_lowercase();
        // `basicly` (→ basically) and `truely` (→ truly) are misspellings.
        if !lb.ends_with("ic") && !LY_EXCEPTIONS.contains(&lb.as_str()) {
            out.push((base, true));
        }
    }
    out
}

/// The US spellings of a UK-spelled `w` (`normalised` → `normalized`). Only this direction: harper
/// knows the US forms, and mapping the other way would accept misspellings (`misspeled` →
/// `misspelled`).
fn spelling_variants(w: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !w.is_ascii() {
        return out;
    }
    let lower = w.to_ascii_lowercase();
    const SUFFIXES: &[(&str, &str)] = &[
        ("isations", "izations"),
        ("isation", "ization"),
        ("ise", "ize"),
        ("ised", "ized"),
        ("ises", "izes"),
        ("ising", "izing"),
        ("iser", "izer"),
        ("isers", "izers"),
        ("isable", "izable"),
        ("yse", "yze"),
        ("ysed", "yzed"),
        ("yses", "yzes"),
        ("ysing", "yzing"),
        ("ogue", "og"),
        ("ogues", "ogs"),
        ("tre", "ter"),
        ("tres", "ters"),
        ("lled", "led"),
        ("lling", "ling"),
        ("ller", "ler"),
        ("llers", "lers"),
        ("ence", "ense"),
    ];
    for (uk, us) in SUFFIXES {
        if lower.ends_with(uk) && lower.len() > uk.len() + 2 {
            out.push(format!("{}{}", &w[..w.len() - uk.len()], us));
        }
    }
    // colour → color, behaviour → behavior.
    if let Some(i) = lower.rfind("our") {
        if i >= 2 {
            out.push(format!("{}or{}", &w[..i], &w[i + 3..]));
        }
    }
    // haemoglobin → hemoglobin, oestrogen → estrogen.
    for pair in ["ae", "oe"] {
        if let Some(i) = lower.find(pair) {
            if i + 2 < lower.len() {
                out.push(format!("{}e{}", &w[..i], &w[i + 2..]));
            }
        }
    }
    out
}

/// Whether a mass-noun finding (`informations`, `an information`) is about a noun that is
/// uncountable in academic English too.
pub(crate) fn is_true_mass_noun(flagged: &str) -> bool {
    let Some(last) = flagged.split_whitespace().last() else { return false };
    let w = last.trim_matches(|c: char| !c.is_alphabetic()).to_lowercase();
    let mut cands = vec![w.clone()];
    if let Some(s) = w.strip_suffix("ies") {
        cands.push(format!("{s}y"));
    }
    if let Some(s) = w.strip_suffix("es") {
        cands.push(s.to_string());
    }
    if let Some(s) = w.strip_suffix('s') {
        cands.push(s.to_string());
    }
    cands.iter().any(|c| MASS_NOUNS.contains(&c.as_str()))
}

// ------------------------------------------------------------------------------- bibliographies

/// The kind of text [`bibliography_words`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BibSource {
    /// A BibTeX / BibLaTeX database (`.bib`): the name, title and venue fields are read.
    BibTeX,
    /// LaTeX source: the contents of its `thebibliography` environments are read.
    LaTeX,
}

/// BibTeX fields whose words are accepted (names, titles, venues, publishers, keywords).
const BIB_FIELDS: &[&str] = &[
    "author", "editor", "translator", "title", "subtitle", "booktitle", "maintitle", "journal",
    "journaltitle", "shortjournal", "shorttitle", "series", "eventtitle", "publisher", "school",
    "institution", "organization", "address", "location", "keywords",
];

/// The words of a bibliography: the names of authors and editors and the words of titles and
/// venues, decoded like prose (`Schr{\"o}dinger` → `Schrödinger`). Words with digits and single
/// letters are skipped. Used as an extra dictionary for the documents that cite these works.
pub fn bibliography_words(text: &str, source: BibSource) -> Vec<String> {
    let fragments = match source {
        BibSource::BibTeX => bib_field_values(text),
        BibSource::LaTeX => thebibliography_blocks(text),
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    // Identical fields yield identical prose. Bound the number of borrowed fields
    // on large databases. Forgetting one simply repeats the parse.
    let mut fields = HashSet::new();
    for fragment in fragments {
        if fields.len() >= 2048 {
            fields.clear();
        }
        if !fields.insert(fragment) {
            continue;
        }
        let extraction = crate::prose::extract(fragment, true, false);
        for chunk in &extraction.chunks {
            for word in chunk.text.split(|c: char| !(c.is_alphabetic() || c == '\'' || c == '’')) {
                let word = word.trim_matches(|c| c == '\'' || c == '’');
                if word.chars().nth(1).is_some() && !seen.contains(word) && word.chars().all(char::is_alphabetic) {
                    seen.insert(word.to_string());
                    out.push(word.to_string());
                }
            }
        }
    }
    out
}

/// The raw values of the [`BIB_FIELDS`] of a `.bib` database (`{...}` or `"..."` values).
fn bib_field_values(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = text[i..].find('=') {
        let eq = i + off;
        i = eq + 1;
        let mut j = eq;
        while j > 0 && b[j - 1].is_ascii_whitespace() {
            j -= 1;
        }
        let name_end = j;
        while j > 0 && (b[j - 1].is_ascii_alphanumeric() || b[j - 1] == b'_' || b[j - 1] == b'-') {
            j -= 1;
        }
        if !BIB_FIELDS.iter().any(|field| field.eq_ignore_ascii_case(&text[j..name_end])) {
            continue;
        }
        let mut k = eq + 1;
        while k < b.len() && b[k].is_ascii_whitespace() {
            k += 1;
        }
        if k >= b.len() {
            break;
        }
        let quoted = match b[k] {
            b'{' => false,
            b'"' => true,
            _ => continue,
        };
        let start = k + 1;
        let mut depth = 0usize;
        let mut m = start;
        while m < b.len() {
            match b[m] {
                b'\\' => {
                    m += 2;
                    continue;
                }
                b'{' => depth += 1,
                b'}' if depth == 0 => break,
                b'}' => depth -= 1,
                b'"' if quoted && depth == 0 => break,
                _ => {}
            }
            m += 1;
        }
        let m = m.min(b.len());
        if let Some(v) = text.get(start..m) {
            out.push(v);
        }
        i = i.max(m);
    }
    out
}

/// The contents of the `thebibliography` environments of a LaTeX source.
fn thebibliography_blocks(text: &str) -> Vec<&str> {
    const BEGIN: &str = "\\begin{thebibliography}";
    const END: &str = "\\end{thebibliography}";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(b) = rest.find(BEGIN) {
        let body = &rest[b + BEGIN.len()..];
        let end = body.find(END).unwrap_or(body.len());
        out.push(&body[..end]);
        rest = &body[end..];
        if rest.is_empty() {
            break;
        }
        rest = &rest[END.len().min(rest.len())..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bibliography_preserves_first_occurrence_across_repeated_fields_and_blocks() {
        let mut bib = String::from(r#"@book{a, AuTHor="Zoë and Müller", title={東京 A É}, url={Ignore}}"#);
        for i in 0..2100 {
            bib.push_str(&format!("\n@misc{{b{i}, title={{Entry {i}}}, editor={{Zoë and Müller}}}}"));
        }
        bib.push_str(r#"@misc{c, TITLE={東京 A É}, publisher={Müller and müller}, subtitle={Schr{\"o}dinger"#);
        assert_eq!(
            bibliography_words(&bib, BibSource::BibTeX),
            ["Zoë", "and", "Müller", "東京", "Entry", "müller", "Schrödinger"],
        );
        let block = r"\begin{thebibliography}{9}\bibitem{a} Müller and Zoë\end{thebibliography}";
        let tex = format!("{block} Outside. {block} \\begin{{thebibliography}}{{1}}\\bibitem{{b}} Last");
        assert_eq!(bibliography_words(&tex, BibSource::LaTeX), ["Müller", "and", "Zoë", "Last"]);
    }

    #[test]
    fn plurals() {
        assert_eq!(plural("qubit"), "qubits");
        assert_eq!(plural("minibatch"), "minibatches");
        assert_eq!(plural("subclass"), "subclasses");
        assert_eq!(plural("cavity"), "cavities");
        assert_eq!(plural("array"), "arrays");
    }

    #[test]
    fn bundled_lists_parse() {
        let words = bundled_words();
        for w in ["photonic", "qubits", "waveguides", "Markovian", "Eq", "nm", "Lindblad"] {
            assert!(words.iter().any(|x| x == w), "{w} missing from the bundled lists");
        }
        assert!(words.iter().all(|w| !w.contains('/') && !w.contains('-')), "a list entry still has a marker or hyphen");
    }

    #[test]
    fn variants() {
        let v = spelling_variants("normalised");
        assert!(v.contains(&"normalized".to_string()), "{v:?}");
        assert!(spelling_variants("colour").contains(&"color".to_string()));
        assert!(spelling_variants("modelling").contains(&"modeling".to_string()));
        assert!(spelling_variants("centre").contains(&"center".to_string()));
    }

    #[test]
    fn mass_nouns() {
        assert!(is_true_mass_noun("informations"));
        assert!(is_true_mass_noun("an information"));
        assert!(is_true_mass_noun("researches"));
        assert!(!is_true_mass_noun("excitations"));
        assert!(!is_true_mass_noun("one excitation"));
        assert!(!is_true_mass_noun("dependences"));
    }

    #[test]
    fn bib_words() {
        let bib = r#"@article{lp2000,
  author = {Okonkwoeze, A. and Tamurakawa, R. M. and Schr{\"o}dinger, E.},
  title = {Dispersion engineering in acoustic lattices},
  journal = "Rep. Prog. Phys.", year = 2000, doi = {10.1088/0034-4885/63/4/201},
  url = {https://example.org/a=b}
}"#;
        let w = bibliography_words(bib, BibSource::BibTeX);
        for x in ["Okonkwoeze", "Tamurakawa", "Schrödinger", "lattices", "Prog"] {
            assert!(w.iter().any(|y| y == x), "{x} not in {w:?}");
        }
        assert!(!w.iter().any(|y| y.contains("https") || y.chars().any(|c| c.is_ascii_digit())), "{w:?}");

        let tex = "Text.\n\\begin{thebibliography}{9}\n\\bibitem{a} K.~Adeyemi and J.~Lindqvist, \\emph{Thermal transport in layered magnets}, Phys. Rev. Lett. (2019).\n\\end{thebibliography}\nMore.";
        let w = bibliography_words(tex, BibSource::LaTeX);
        assert!(w.iter().any(|y| y == "Adeyemi") && w.iter().any(|y| y == "magnets"), "{w:?}");
        assert!(!w.iter().any(|y| y == "Text" || y == "More"), "{w:?}");
    }
}
