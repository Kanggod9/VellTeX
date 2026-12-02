//! Spelling and grammar checking of extracted prose with [`harper_core`].
//!
//! * The curated dictionary is loaded once; one [`LintGroup`] per worker thread and dialect
//!   is kept in a pool (a `LintGroup` needs `&mut` to lint).
//! * Results are cached per prose chunk (paragraph) text, so on every keystroke only the
//!   edited paragraph is re-checked. The cache stores raw results; per-call options (user
//!   words, enabled categories, disabled rules) are applied afterwards.
//! * Cold runs over many chunks are spread across threads.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use harper_core::linting::{LintGroup, LintKind, Suggestion};
use harper_core::parsers::PlainEnglish;
use harper_core::spell::FstDictionary;
use harper_core::{Dialect, Document};

use crate::prose::Chunk;
use crate::{LintOptions, RawDiag, Severity, MAX_SUGGESTIONS};

/// Maximum number of cached chunk results (per dialect) before old entries are evicted.
const CACHE_CAPACITY: usize = 50_000;
/// Total characters of uncached prose above which the work is split across threads.
const PARALLEL_THRESHOLD: usize = 6_000;
/// Maximum number of worker threads for a cold run.
const MAX_THREADS: usize = 8;
/// Number of idle rule sets kept per dialect after a parallel run.
const POOL_KEEP: usize = 2;
/// Number of supported dialects (index space of [`dialect_index`]).
const DIALECTS: usize = 5;

/// Harper rules that misfire on prose extracted from LaTeX (fragments such as table cells,
/// list items and titles, placeholders for math/citations) or that are too opinionated for
/// academic writing.
const DISABLED_HARPER_RULES: &[&str] = &[
    // List items, table cells and titles legitimately start in lowercase or lack a period.
    "SentenceCapitalization",
    // Long sentences are normal in academic prose.
    "LongSentences",
    // Whitespace is normalised by the extractor; LaTeX ignores repeated spaces anyway.
    "Spaces",
    // Extraction turns ``...'' into straight quotes; quote pairing is checked structurally.
    "UnclosedQuotes",
    // Flags correct academic phrasing such as "considerably less than".
    "VeryLess",
    // Flags valid technical negatives such as "unclosed", "unweighted".
    "WrongNegative",
    // "over all nodes/pairs/runs" is ubiquitous (and correct) in mathematical writing.
    "Overall",
];

/// Maps a BCP-47-ish dialect string to a harper [`Dialect`] (default: American).
pub(crate) fn dialect_from_str(s: &str) -> Dialect {
    match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "en-gb" | "en-uk" | "gb" | "uk" | "british" => Dialect::British,
        "en-ca" | "ca" | "canadian" => Dialect::Canadian,
        "en-au" | "au" | "australian" => Dialect::Australian,
        "en-in" | "in" | "indian" => Dialect::Indian,
        _ => Dialect::American,
    }
}

fn dialect_index(d: Dialect) -> usize {
    match d {
        Dialect::American => 0,
        Dialect::British => 1,
        Dialect::Canadian => 2,
        Dialect::Australian => 3,
        Dialect::Indian => 4,
    }
}

/// One harper result in chunk-local char coordinates.
#[derive(Debug, Clone)]
pub(crate) struct CachedLint {
    start: u32,
    end: u32,
    rule: Arc<str>,
    kind: LintKind,
    priority: u8,
    message: String,
    suggestions: Vec<String>,
}

struct CacheEntry {
    lints: Arc<[CachedLint]>,
    last_used: u64,
}

#[derive(Default)]
struct Cache {
    maps: [HashMap<String, CacheEntry>; DIALECTS],
    tick: u64,
}

impl Cache {
    fn evict_if_needed(&mut self, di: usize) {
        let map = &mut self.maps[di];
        if map.len() <= CACHE_CAPACITY {
            return;
        }
        // Drop the least recently used half.
        let mut ticks: Vec<u64> = map.values().map(|e| e.last_used).collect();
        let mid = ticks.len() / 2;
        let (_, median, _) = ticks.select_nth_unstable(mid);
        let cutoff = *median;
        map.retain(|_, e| e.last_used > cutoff);
    }
}

/// The harper-backed spelling/grammar engine.
pub(crate) struct Harper {
    dict: Arc<FstDictionary>,
    pools: [Mutex<Vec<LintGroup>>; DIALECTS],
    cache: Mutex<Cache>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Harper {
    /// Loads the dictionary and prepares (and warms up) an American-English rule set.
    pub(crate) fn new() -> Self {
        let dict = FstDictionary::curated();
        let this = Self {
            dict,
            pools: Default::default(),
            cache: Mutex::new(Cache::default()),
        };
        let mut group = this.make_group(Dialect::American);
        // Warm up lazily initialised harper internals.
        let _ = lint_text(
            &mut group,
            &this.dict,
            "This is a short warm-up sentence, which isn't checked for anything.",
        );
        lock(&this.pools[0]).push(group);
        this
    }

    fn make_group(&self, dialect: Dialect) -> LintGroup {
        let mut group = LintGroup::new_curated(self.dict.clone(), dialect);
        for rule in DISABLED_HARPER_RULES {
            group.config.set_rule_enabled(*rule, false);
        }
        group
    }

    fn take_group(&self, dialect: Dialect) -> LintGroup {
        let popped = lock(&self.pools[dialect_index(dialect)]).pop();
        popped.unwrap_or_else(|| self.make_group(dialect))
    }

    fn return_group(&self, dialect: Dialect, group: LintGroup) {
        lock(&self.pools[dialect_index(dialect)]).push(group);
    }

    /// Checks `chunks` and appends spelling/grammar diagnostics (byte offsets) to `out`.
    pub(crate) fn lint_chunks(
        &self,
        chunks: &[Chunk],
        dialect: Dialect,
        opts: &LintOptions,
        src: &str,
        out: &mut Vec<RawDiag>,
    ) {
        let di = dialect_index(dialect);
        let mut results: Vec<Option<Arc<[CachedLint]>>> = vec![None; chunks.len()];

        // 1. cache lookup
        let mut misses: Vec<usize> = Vec::new();
        {
            let mut cache = lock(&self.cache);
            cache.tick += 1;
            let tick = cache.tick;
            let map = &mut cache.maps[di];
            let mut seen: HashSet<&str> = HashSet::new();
            for (i, chunk) in chunks.iter().enumerate() {
                if let Some(e) = map.get_mut(chunk.text.as_str()) {
                    e.last_used = tick;
                    results[i] = Some(e.lints.clone());
                } else if seen.insert(chunk.text.as_str()) {
                    misses.push(i);
                }
            }
        }

        // 2. compute misses (possibly in parallel) and store them
        if !misses.is_empty() {
            let computed = self.compute(chunks, &misses, dialect);
            let mut cache = lock(&self.cache);
            let tick = cache.tick;
            let map = &mut cache.maps[di];
            for (i, lints) in computed {
                map.insert(
                    chunks[i].text.clone(),
                    CacheEntry {
                        lints: lints.clone(),
                        last_used: tick,
                    },
                );
                results[i] = Some(lints);
            }
            // Duplicate chunk texts that were deduplicated before computing.
            for (i, chunk) in chunks.iter().enumerate() {
                if results[i].is_none() {
                    results[i] = map.get(chunk.text.as_str()).map(|e| e.lints.clone());
                }
            }
            cache.evict_if_needed(di);
        }

        // 3. apply per-call options and map back to the source
        let user = UserWords::new(&opts.user_words);
        for (chunk, lints) in chunks.iter().zip(results) {
            let Some(lints) = lints else { continue };
            for l in lints.iter() {
                if let Some(d) = to_diag(chunk, l, opts, &user, src) {
                    out.push(d);
                }
            }
        }
    }

    fn compute(
        &self,
        chunks: &[Chunk],
        misses: &[usize],
        dialect: Dialect,
    ) -> Vec<(usize, Arc<[CachedLint]>)> {
        let total: usize = misses.iter().map(|&i| chunks[i].text.len()).sum();
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(MAX_THREADS)
            .min(misses.len());
        if total < PARALLEL_THRESHOLD || threads < 2 {
            let mut group = self.take_group(dialect);
            let out = misses
                .iter()
                .map(|&i| (i, lint_text(&mut group, &self.dict, &chunks[i].text)))
                .collect();
            self.return_group(dialect, group);
            return out;
        }

        // Balance buckets by text length (largest first, into the lightest bucket).
        let mut order: Vec<usize> = misses.to_vec();
        order.sort_by_key(|&i| std::cmp::Reverse(chunks[i].text.len()));
        let mut buckets: Vec<(usize, Vec<usize>)> = vec![(0, Vec::new()); threads];
        for i in order {
            if let Some(b) = buckets.iter_mut().min_by_key(|b| b.0) {
                b.0 += chunks[i].text.len();
                b.1.push(i);
            }
        }

        let out = std::thread::scope(|scope| {
            let handles: Vec<_> = buckets
                .into_iter()
                .map(|(_, bucket)| {
                    scope.spawn(move || {
                        let mut group = self.take_group(dialect);
                        let out: Vec<_> = bucket
                            .iter()
                            .map(|&i| (i, lint_text(&mut group, &self.dict, &chunks[i].text)))
                            .collect();
                        self.return_group(dialect, group);
                        out
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        // Each rule set costs ~15-20 MB; re-creating one takes only a few ms once harper is
        // warm, so do not keep the extra workers' sets around.
        lock(&self.pools[dialect_index(dialect)]).truncate(POOL_KEEP);
        out
    }
}

/// Runs harper on one chunk of prose.
fn lint_text(group: &mut LintGroup, dict: &Arc<FstDictionary>, text: &str) -> Arc<[CachedLint]> {
    let doc = Document::new(text, &PlainEnglish, dict.as_ref());
    let chars = doc.get_source();
    let mut out: Vec<CachedLint> = Vec::new();
    for (rule, lints) in group.organized_lints(&doc) {
        let rule: Arc<str> = Arc::from(format!("harper:{rule}"));
        for lint in lints {
            let (start, end) = (lint.span.start, lint.span.end);
            if start >= end || end > chars.len() {
                continue;
            }
            if lint.lint_kind == LintKind::Spelling && !looks_like_prose_word(chars, start, end) {
                continue;
            }
            let original: String = chars[start..end].iter().collect();
            let suggestions = lint
                .suggestions
                .iter()
                .map(|s| match s {
                    Suggestion::ReplaceWith(cs) => cs.iter().collect::<String>(),
                    Suggestion::InsertAfter(cs) => {
                        let mut s = original.clone();
                        s.extend(cs.iter());
                        s
                    }
                    Suggestion::Remove => String::new(),
                })
                .filter(|s| s != &original)
                .take(MAX_SUGGESTIONS)
                .collect();
            out.push(CachedLint {
                start: start as u32,
                end: end as u32,
                rule: rule.clone(),
                kind: lint.lint_kind,
                priority: lint.priority,
                message: lint.message,
                suggestions,
            });
        }
    }
    // Several rules may flag the same span (e.g. `teh`: SpellCheck and The); keep the most
    // important one.
    out.sort_by_key(|l| (l.start, l.end, l.priority));
    out.dedup_by(|b, a| a.start == b.start && a.end == b.end);
    out.into()
}

/// Filters spelling lints on things that are not prose words: words with digits, acronyms,
/// camelCase identifiers, file names, paths, e-mail addresses and the like.
fn looks_like_prose_word(chars: &[char], start: usize, end: usize) -> bool {
    let word = &chars[start..end];
    let letters = word.iter().filter(|c| c.is_alphabetic()).count();
    if letters < 2 || word.iter().any(|c| c.is_numeric()) {
        return false;
    }
    let upper = word.iter().filter(|c| c.is_uppercase()).count();
    let lower = word.iter().filter(|c| c.is_lowercase()).count();
    if upper >= 2 && lower == 0 {
        return false; // ACRONYM
    }
    if word
        .windows(2)
        .any(|w| w[0].is_lowercase() && w[1].is_uppercase())
    {
        return false; // camelCase / LaTeX
    }
    let prev = start.checked_sub(1).map(|i| chars[i]);
    let next = chars.get(end).copied();
    let after_next = chars.get(end + 1).copied();
    if matches!(
        prev,
        Some('.' | '/' | '\\' | '_' | '@' | ':' | '#' | '=' | '~')
    ) {
        return false;
    }
    if matches!(next, Some('/' | '\\' | '_' | '@' | '=' | '(')) {
        return false;
    }
    if matches!(next, Some('.' | ':')) && after_next.is_some_and(|c| c.is_alphanumeric()) {
        return false; // file.ext, host.name, key:value
    }
    true
}

/// The user/project dictionary for one call.
struct UserWords<'a> {
    exact: HashSet<&'a str>,
    lower: HashSet<String>,
}

impl<'a> UserWords<'a> {
    fn new(words: &'a [String]) -> Self {
        Self {
            exact: words.iter().map(|w| w.trim()).collect(),
            lower: words.iter().map(|w| w.trim().to_lowercase()).collect(),
        }
    }

    fn contains(&self, word: &str) -> bool {
        if self.exact.is_empty() {
            return false;
        }
        self.exact.contains(word) || self.lower.contains(&word.to_lowercase())
    }
}

fn severity_of(kind: LintKind) -> Severity {
    match kind {
        LintKind::Spelling
        | LintKind::Typo
        | LintKind::Grammar
        | LintKind::Agreement
        | LintKind::Repetition
        | LintKind::Capitalization
        | LintKind::Punctuation
        | LintKind::BoundaryError
        | LintKind::Malapropism
        | LintKind::Eggcorn
        | LintKind::WordOrder
        | LintKind::Miscellaneous => Severity::Warning,
        _ => Severity::Info,
    }
}

/// Whether `a` and `b` are equal when every whitespace run is considered equal.
fn eq_modulo_whitespace(a: &str, b: &str) -> bool {
    let mut x = a.split_whitespace();
    let mut y = b.split_whitespace();
    loop {
        match (x.next(), y.next()) {
            (None, None) => {
                return a.starts_with(char::is_whitespace) == b.starts_with(char::is_whitespace)
                    && a.ends_with(char::is_whitespace) == b.ends_with(char::is_whitespace)
            }
            (Some(p), Some(q)) if p == q => {}
            _ => return false,
        }
    }
}

fn to_diag(
    chunk: &Chunk,
    l: &CachedLint,
    opts: &LintOptions,
    user: &UserWords<'_>,
    src: &str,
) -> Option<RawDiag> {
    let spelling = l.kind == LintKind::Spelling;
    if (spelling && !opts.spelling) || (!spelling && !opts.grammar) {
        return None;
    }
    if !opts.disabled_rules.is_empty() {
        let kind_id = format!("harper:{}", l.kind.to_string_key());
        if opts
            .disabled_rules
            .iter()
            .any(|r| r.as_str() == &*l.rule || *r == kind_id)
        {
            return None;
        }
    }
    let (start, end) = (l.start as usize, l.end as usize);
    // Grammar involving placeholders (math, citations, code) cannot be judged reliably:
    // e.g. two adjacent formulas look like a repeated word, and the article before `$k$`
    // depends on how the formula is read.
    if !spelling {
        let mut check_end = end;
        if &*l.rule == "harper:AnA" {
            check_end = chunk
                .text
                .chars()
                .skip(end)
                .take_while(|c| c.is_whitespace())
                .count()
                + end
                + 1;
        }
        if chunk.has_placeholder(start, check_end) {
            return None;
        }
    }
    let prose: String = chunk.text.chars().skip(start).take(end - start).collect();
    if spelling && user.contains(&prose) {
        return None;
    }
    let (from, to) = chunk.source_range(start, end)?;
    let source = src.get(from..to)?;
    // Suggestions are only safe when the flagged source text is plain prose (no markup
    // inside the span), otherwise applying them would destroy LaTeX code.
    let suggestions = if eq_modulo_whitespace(source, &prose) {
        l.suggestions.clone()
    } else {
        Vec::new()
    };
    Some(RawDiag {
        from,
        to,
        severity: severity_of(l.kind),
        kind: if spelling { "spelling" } else { "grammar" },
        rule: l.rule.to_string(),
        message: l.message.clone(),
        suggestions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> bool {
        let chars: Vec<char> = s.chars().collect();
        let start = s.find('[').unwrap();
        let end = s.find(']').unwrap() - 1;
        let chars: Vec<char> = chars
            .into_iter()
            .filter(|&c| c != '[' && c != ']')
            .collect();
        looks_like_prose_word(&chars, start, end)
    }

    #[test]
    fn prose_word_filter() {
        assert!(w("a [wrod] here"));
        assert!(!w("the [NASA] team"));
        assert!(!w("[iPhone] x"));
        assert!(!w("file [main].tex"));
        assert!(!w("[abc123] x"));
        assert!(!w("me@[host] x"));
        assert!(w("end of [sentnce]. Next"));
    }

    #[test]
    fn whitespace_equality() {
        assert!(eq_modulo_whitespace("the\n  the", "the the"));
        assert!(!eq_modulo_whitespace("the \\emph{the", "the the"));
    }

    #[test]
    fn dialects() {
        assert_eq!(dialect_from_str("en-GB"), Dialect::British);
        assert_eq!(dialect_from_str("en_AU"), Dialect::Australian);
        assert_eq!(dialect_from_str("en-CA"), Dialect::Canadian);
        assert_eq!(dialect_from_str("xx"), Dialect::American);
    }
}
