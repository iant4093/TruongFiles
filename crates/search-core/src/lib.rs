//! In-memory name matching. Each hit borrows its path until the caller
//! serializes the top results. No SQLite roundtrip on a filename keystroke.
use globset::{GlobBuilder, GlobMatcher};
use nucleo_matcher::{
    pattern::{Atom, AtomKind, CaseMatching, Normalization},
    Matcher, Utf32Str,
};
use std::{cmp::Reverse, collections::BTreeMap, sync::Arc};

use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

mod folders;
mod series;
const MAX_RESULTS: usize = 500;

fn bit(b: u8) -> u64 {
    match b {
        b'0'..=b'9' => 1 << (b - b'0'),
        b'a'..=b'z' => 1 << (10 + b - b'a'),
        b'A'..=b'Z' => 1 << (10 + b - b'A'),
        _ => 0,
    }
}

fn letters(s: &str) -> u64 {
    s.bytes().fold(0, |mask, b| mask | bit(b))
}

fn lowercase(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.to_lowercase().nfc().collect()
    }
}

// A plain Latin search can also find accented names. Strip combining
// marks only after Latin letters so other writing systems stay intact.
fn latin_alias(folded: &str) -> Option<Box<str>> {
    if folded.is_ascii() {
        return None;
    }
    let mut latin = false;
    let mut changed = false;
    let mut plain = String::with_capacity(folded.len());
    for ch in folded.nfd() {
        if latin && is_combining_mark(ch) {
            changed = true;
            continue;
        }
        let ch = if ch == 'đ' {
            changed = true;
            'd'
        } else {
            ch
        };
        latin = ch.is_ascii_alphabetic();
        plain.push(ch);
    }
    changed.then(|| {
        if plain.is_ascii() {
            plain.into_boxed_str()
        } else {
            plain.nfc().collect::<String>().into_boxed_str()
        }
    })
}

// The prefilter must admit every possible Nucleo match, including
// letters introduced by the matcher's own Unicode normalization.
fn membership(folded: &str, alias: Option<&str>) -> u64 {
    let mut mask = letters(folded);
    if let Some(plain) = alias {
        mask |= letters(plain);
    }
    if !folded.is_ascii() {
        for ch in folded.chars().filter(|ch| !ch.is_ascii()) {
            let normalized = nucleo_matcher::chars::normalize(ch);
            if normalized.is_ascii() {
                mask |= bit(normalized as u8);
            }
        }
    }
    mask
}
#[derive(Debug, Clone)]
pub struct Record {
    pub path: Arc<str>,
    offset: u32,
    // Keep both spellings in one allocation. Most rows have no alias.
    alias_at: u32,
    spellings: Box<str>,
    mask: u64,
    pub size: Option<u64>,
    pub modified: Option<i64>,
}
impl Record {
    pub fn new(path: String, size: Option<u64>, modified: Option<i64>) -> Self {
        let offset = path.rfind(['\\', '/']).map_or(0, |pos| pos + 1);
        let mut folded = lowercase(&path[offset..]);
        let alias = latin_alias(&folded);
        let mask = membership(&folded, alias.as_deref());
        let alias_at = if let Some(alias) = alias {
            let at = folded.len() as u32;
            folded.push_str(&alias);
            at
        } else {
            0
        };
        Self {
            path: path.into(),
            offset: offset as u32,
            mask,
            alias_at,
            spellings: folded.into_boxed_str(),
            size,
            modified,
        }
    }
    fn folded(&self) -> &str {
        if self.alias_at == 0 {
            &self.spellings
        } else {
            &self.spellings[..self.alias_at as usize]
        }
    }
    fn alias(&self) -> Option<&str> {
        (self.alias_at != 0).then(|| &self.spellings[self.alias_at as usize..])
    }
    pub fn name(&self) -> &str {
        &self.path[self.offset as usize..]
    }
    pub fn parent(&self) -> &str {
        let folder = &self.path[..self.offset as usize];
        if folder.len() == 1 || folder.ends_with(":\\") {
            folder
        } else {
            folder.trim_end_matches(['/', '\\'])
        }
    }
}

/// Transposed membership masks. Intersect the columns for all the query
/// letters 64 names at a time, before touching heap-allocated paths.
#[derive(Default)]
pub struct Arena {
    rows: Vec<Record>,
    columns: Vec<Vec<u64>>,
    positions: Option<BTreeMap<Arc<str>, usize>>,
    series: series::Series,
    folders: folders::Folders,
}
impl std::ops::Deref for Arena {
    type Target = [Record];
    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}
impl From<Vec<Record>> for Arena {
    fn from(rows: Vec<Record>) -> Self {
        let mut columns = vec![vec![0; rows.len().div_ceil(64)]; 64];
        for (i, row) in rows.iter().enumerate() {
            let mut mask = row.mask;
            while mask != 0 {
                let col = mask.trailing_zeros() as usize;
                columns[col][i / 64] |= 1u64 << (i % 64);
                mask &= mask - 1;
            }
        }
        Self {
            series: series::Series::build(&rows),
            folders: Default::default(),
            rows,
            columns,
            positions: None,
        }
    }
}
impl Arena {
    /// Only a local root with an active watcher needs an ordered path index.
    /// Its keys share the records' UTF-8 storage, including on very long paths.
    pub fn tracked(mut rows: Vec<Record>) -> Self {
        let mut positions = BTreeMap::new();
        // Coalesce duplicate updates in the same batch. The last metadata wins.
        if !rows.is_empty() {
            positions = rows
                .iter()
                .enumerate()
                .map(|(i, r)| (r.path.clone(), i))
                .collect();
            if positions.len() != rows.len() {
                let mut index = 0;
                rows.retain(|row| {
                    let keep = positions.get(&row.path) == Some(&index);
                    index += 1;
                    keep
                });
                for (i, row) in rows.iter().enumerate() {
                    positions.insert(row.path.clone(), i);
                }
            }
        }
        let mut arena = Self::from(rows);
        arena.positions = Some(positions);
        arena
    }

    /// Gather exactly one changed entry and all of its descendants. The separator
    /// prevents events for a directory like "DCIM" from touching "DCIM-old".
    pub fn subtree(&self, path: &str, separator: char, out: &mut Vec<String>) {
        let prefix = format!("{}{separator}", path.trim_end_matches(separator));
        if let Some(positions) = &self.positions {
            if positions.contains_key(path) {
                out.push(path.to_owned());
            }
            let bounds = (
                std::ops::Bound::Included(prefix.as_str()),
                std::ops::Bound::Unbounded,
            );
            for (child, _) in positions.range::<str, _>(bounds) {
                if !child.starts_with(&prefix) {
                    break;
                }
                out.push(child.to_string());
            }
        } else {
            out.extend(
                self.rows
                    .iter()
                    .filter(|r| r.path.as_ref() == path || r.path.starts_with(&prefix))
                    .map(|r| r.path.to_string()),
            );
        }
    }

    /// Swap a removed slot with the last record and patch just their affected bits.
    /// A file save doesn't require rescanning all names or rebuilding the bitsets.
    pub fn update_paths(&mut self, removed: &[String], additional: Vec<Record>) {
        self.folders.reset();
        if self.positions.is_none() {
            *self = Self::tracked(std::mem::take(&mut self.rows));
        }
        let Some(positions) = &mut self.positions else {
            return;
        };
        let toggle = |columns: &mut [Vec<u64>], index: usize, mut delta: u64| {
            let bit = 1u64 << (index % 64);
            while delta != 0 {
                columns[delta.trailing_zeros() as usize][index / 64] ^= bit;
                delta &= delta - 1;
            }
        };
        for path in removed {
            let Some(index) = positions.remove(path.as_str()) else {
                continue;
            };
            let old = self.rows.swap_remove(index);
            let end = self.rows.len();
            self.series.remove(index, end);
            if let Some(moved) = self.rows.get(index) {
                positions.insert(moved.path.clone(), index);
                toggle(&mut self.columns, index, old.mask ^ moved.mask);
                toggle(&mut self.columns, end, moved.mask);
            } else {
                toggle(&mut self.columns, end, old.mask);
            }
            if end.is_multiple_of(64) {
                for col in &mut self.columns {
                    col.pop();
                }
            }
        }
        for row in additional {
            if let Some(&index) = positions.get(&row.path) {
                toggle(&mut self.columns, index, self.rows[index].mask ^ row.mask);
                self.series.remove(index, index);
                self.rows[index] = row;
            } else {
                let index = self.rows.len();
                if index.is_multiple_of(64) {
                    for col in &mut self.columns {
                        col.push(0);
                    }
                }
                toggle(&mut self.columns, index, row.mask);
                positions.insert(row.path.clone(), index);
                self.rows.push(row);
            }
        }
    }
    pub fn candidates<'a>(&'a self, query: &Query) -> impl Iterator<Item = &'a Record> + Clone {
        self.ranked_candidates(query, false)
    }

    /// Pass complete_root only if no path/content filters outside Query::best
    /// can remove a member of a repeated sequence before ranking.
    pub fn ranked_candidates<'a>(
        &'a self,
        query: &Query,
        complete_root: bool,
    ) -> impl Iterator<Item = &'a Record> + Clone {
        self.ranked_paths(query, complete_root, None, || false)
    }

    /// Pass a native prefix with its trailing path separator to limit a
    /// ranking to descendants of one folder. The folder itself is omitted.
    pub fn ranked_paths<'a>(
        &'a self,
        query: &Query,
        complete_root: bool,
        prefix: Option<&str>,
        stale: impl Fn() -> bool,
    ) -> impl Iterator<Item = &'a Record> + Clone {
        let mask = query.mask;
        let paths = prefix.map(|key| self.folders.membership(self, key, stale));
        let suppressed = if complete_root && paths.is_none() {
            self.series.suppressed(query, &self.rows)
        } else {
            Vec::new()
        };
        let mut word = 0;
        let mut batch = 0u64;
        std::iter::from_fn(move || {
            while batch == 0 {
                if word >= self.rows.len().div_ceil(64) {
                    return None;
                }
                batch = match &paths {
                    Some(allowed) => allowed.get(word).copied().unwrap_or(0),
                    None => !suppressed.get(word).copied().unwrap_or(0),
                };
                let mut needed = mask;
                while needed != 0 && batch != 0 {
                    batch &= self.columns[needed.trailing_zeros() as usize][word];
                    needed &= needed - 1;
                }
                word += 1;
            }
            let index = (word - 1) * 64 + batch.trailing_zeros() as usize;
            batch &= batch - 1;
            self.rows.get(index)
        })
    }
}

enum NamePattern {
    Prefix(String),
    Suffix(String),
    Glob(GlobMatcher),
}

impl NamePattern {
    fn compile(part: &str) -> Result<Self, String> {
        let plain = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        };
        if let Some(suffix) = part.strip_prefix('*').filter(|p| plain(p)) {
            return Ok(Self::Suffix(suffix.to_owned()));
        }
        if let Some(prefix) = part.strip_suffix('*').filter(|p| plain(p)) {
            return Ok(Self::Prefix(prefix.to_owned()));
        }
        Ok(Self::Glob(
            GlobBuilder::new(part)
                .case_insensitive(true)
                .build()
                .map_err(|e| e.to_string())?
                .compile_matcher(),
        ))
    }
    fn mask(&self) -> u64 {
        match self {
            Self::Prefix(p) | Self::Suffix(p) => letters(p),
            Self::Glob(_) => 0,
        }
    }
    fn matches(&self, row: &Record) -> bool {
        match self {
            Self::Prefix(p) => row.folded().starts_with(p),
            Self::Suffix(p) => row.folded().ends_with(p),
            Self::Glob(g) => g.is_match(row.name()),
        }
    }
}

#[derive(Default)]
pub struct Query {
    mask: u64,
    name: String,
    parts: Vec<String>,
    patterns: Vec<NamePattern>,
    quoted: bool,
    ext: Vec<String>,
    folder: Option<bool>,
    min: Option<u64>,
    max: Option<u64>,
    after: Option<i64>,
    before: Option<i64>,
    pub content: Option<String>,
}

fn size(value: &str) -> Result<u64, String> {
    let value = value.trim_end_matches('b');
    let (number, factor) = match value.as_bytes().last() {
        Some(b'k') => (&value[..value.len() - 1], 1024),
        Some(b'm') => (&value[..value.len() - 1], 1024 * 1024),
        Some(b'g') => (&value[..value.len() - 1], 1024 * 1024 * 1024),
        _ => (value, 1),
    };
    number
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(factor))
        .ok_or_else(|| "Use sizes like 50kb or 2gb.".into())
}
fn date(value: &str) -> Result<i64, String> {
    let parts: Vec<_> = value
        .split('-')
        .map(|v| v.parse::<i64>().unwrap_or(-1))
        .collect();
    if let &[mut y, m, d] = parts.as_slice() {
        if (1..=9999).contains(&y) && (1..=12).contains(&m) {
            let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
            let last = match m {
                2 if leap => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            if (1..=last).contains(&d) {
                // Gregorian day number relative to the Unix epoch (UTC).
                y -= i64::from(m <= 2);
                let era = y / 400;
                let yy = y % 400;
                let day = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
                return Ok(
                    (era * 146097 + yy * 365 + yy / 4 - yy / 100 + day - 719468) * 86_400_000
                );
            }
        }
    }
    Err("Use a date like 2026-01-31.".into())
}

impl Query {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 1024 {
            return Err("Shorten the search query.".into());
        }
        let mut query = Self::default();
        let lower = lowercase(text);
        let mut words = vec![];
        // Whitespace separates filters outside quotes. Keep a partially
        // typed phrase together while the closing quote is still missing.
        let mut quoted = false;
        for part in lower
            .split(|ch: char| {
                if ch == '"' {
                    quoted = !quoted;
                }
                ch.is_whitespace() && !quoted
            })
            .filter(|part| !part.is_empty())
        {
            if part.starts_with('"') {
                let literal = part.trim_matches('"');
                if !literal.is_empty() {
                    query.quoted = true;
                    words.push(literal.to_string());
                }
                continue;
            }
            if let Some(ext) = part.strip_prefix("ext:") {
                query
                    .ext
                    .extend(ext.split(',').map(|v| v.trim_start_matches('.').to_owned()));
            } else if matches!(part, "type:folder" | "type:dir" | "kind:folder") {
                query.folder = Some(true);
            } else if matches!(part, "type:file" | "kind:file") {
                query.folder = Some(false);
            } else if let Some(v) = part
                .strip_prefix("size:>")
                .or_else(|| part.strip_prefix("size>"))
            {
                query.min = Some(size(v)?);
            } else if let Some(v) = part
                .strip_prefix("size:<")
                .or_else(|| part.strip_prefix("size<"))
            {
                query.max = Some(size(v)?);
            } else if let Some(v) = part.strip_prefix("after:") {
                query.after = Some(date(v)?);
            } else if let Some(v) = part.strip_prefix("before:") {
                query.before = Some(date(v)?);
            } else if let Some(v) = part.strip_prefix("content:") {
                query.content = Some(v.trim_matches('"').to_owned());
            } else if part.contains(['*', '?']) {
                query.patterns.push(NamePattern::compile(part)?);
            } else {
                words.push(part.to_string());
            }
        }
        query.name = words.join(" ");
        // All extension and glob alternatives are ORs within their group.
        // Only their shared characters are safe for prefiltering.
        query.mask = letters(&query.name)
            | query
                .ext
                .iter()
                .map(|s| letters(s))
                .reduce(|a, b| a & b)
                .unwrap_or(0)
            | query
                .patterns
                .iter()
                .map(NamePattern::mask)
                .reduce(|a, b| a & b)
                .unwrap_or(0);
        query.parts = words;
        Ok(query)
    }
    fn filter(&self, e: &Record) -> bool {
        self.metadata_filter(e) && self.name_filter(e)
    }
    fn metadata_filter(&self, e: &Record) -> bool {
        if self.folder.is_some_and(|dir| e.size.is_none() != dir) {
            return false;
        }
        if self.min.is_some_and(|n| e.size.is_none_or(|v| v <= n))
            || self.max.is_some_and(|n| e.size.is_none_or(|v| v >= n))
        {
            return false;
        }
        if self.after.is_some_and(|n| e.modified.is_none_or(|v| v < n))
            || self
                .before
                .is_some_and(|n| e.modified.is_none_or(|v| v >= n))
        {
            return false;
        }
        true
    }
    fn name_filter(&self, e: &Record) -> bool {
        if !self.ext.is_empty()
            && (e.size.is_none()
                || !e
                    .folded()
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| self.ext.iter().any(|s| s == ext)))
        {
            return false;
        }
        self.patterns.is_empty() || self.patterns.iter().any(|p| p.matches(e))
    }
    fn direct(&self, name: &str, finder: &memchr::memmem::Finder<'_>) -> Option<u32> {
        if self.name.is_empty() {
            return Some(100_000);
        }
        if let Some(i) = finder.find(name.as_bytes()) {
            return Some(if i == 0 {
                if name.len() == self.name.len() {
                    500_000
                } else {
                    400_000
                }
            } else {
                300_000 - i.min(30_000) as u32
            });
        }
        if self.parts.len() > 1 && self.parts.iter().all(|p| name.contains(p)) {
            return Some(200_000);
        }
        None
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Hit<'a> {
    pub group: usize,
    pub row: &'a Record,
    pub score: u32,
}

/// Apply the same tie breakers when merging results from several indexes.
pub fn compare_hits(a: &Hit<'_>, b: &Hit<'_>) -> std::cmp::Ordering {
    // Comparing lengths must not fault in an entire path allocation for
    // every tied candidate in a broad query.
    let key = |hit: &Hit<'_>| {
        (
            Reverse(hit.score),
            hit.row.path.len() - hit.row.offset as usize,
        )
    };
    key(a)
        .cmp(&key(b))
        .then_with(|| a.row.folded().cmp(b.row.folded()))
        .then_with(|| a.row.path.cmp(&b.row.path))
        .then_with(|| a.group.cmp(&b.group))
}

struct FuzzyScores<'a> {
    atom: Atom,
    matcher: Matcher,
    chars: Vec<char>,
    ignore_digits: bool,
    recent: [Option<(&'a str, Option<u16>)>; 16],
}
impl<'a> FuzzyScores<'a> {
    fn new(term: &str) -> Self {
        Self {
            atom: Atom::new(
                term,
                CaseMatching::Ignore,
                Normalization::Smart,
                AtomKind::Fuzzy,
                false,
            ),
            matcher: Matcher::new(nucleo_matcher::Config::DEFAULT),
            chars: Vec::new(),
            ignore_digits: term.is_ascii() && !term.bytes().any(|b| b.is_ascii_digit()),
            recent: [None; 16],
        }
    }
    fn score(&mut self, name: &'a str) -> Option<u16> {
        // With no digits in the query, Nucleo treats all ASCII digits
        // identically. Numbered photo sequences only need one score.
        let slot = &mut self.recent[name.len() % 16];
        let numbered = self.ignore_digits && name.len() <= 256 && name.is_ascii();
        if numbered {
            if let Some((other, value)) = *slot {
                if name.len() == other.len()
                    && name
                        .bytes()
                        .zip(other.bytes())
                        .all(|(a, b)| a == b || (a.is_ascii_digit() && b.is_ascii_digit()))
                {
                    return value;
                }
            }
        }
        let value = self
            .atom
            .score(Utf32Str::new(name, &mut self.chars), &mut self.matcher);
        if numbered {
            *slot = Some((name, value));
        }
        value
    }
}

impl Query {
    pub fn best<'a>(
        &self,
        records: impl Iterator<Item = (usize, &'a Record)>,
        limit: usize,
        stale: impl Fn() -> bool,
    ) -> Vec<Hit<'a>> {
        let limit = limit.clamp(1, MAX_RESULTS);
        let mut results = Vec::with_capacity(2 * limit);
        let mut threshold = None;
        let mut add = |hit: Hit<'a>| {
            // Once we have a complete top set, only a better result can
            // displace its last member. Refresh the bound in small batches.
            if threshold
                .as_ref()
                .is_some_and(|last| !compare_hits(&hit, last).is_lt())
                || !self.filter(hit.row)
            {
                return false;
            }
            results.push(hit);
            if results.len() == limit * 2 {
                results.select_nth_unstable_by(limit - 1, compare_hits);
                results.truncate(limit);
                threshold = results.last().copied();
            }
            true
        };
        let ascii = self.name.is_ascii();
        let mut fuzzy = None;
        let mut score_fuzzy = |row: &'a Record| {
            let scorer = fuzzy.get_or_insert_with(|| FuzzyScores::new(&self.name));
            let name = if ascii {
                row.alias().unwrap_or_else(|| row.name())
            } else {
                row.name()
            };
            scorer.score(name).map(u32::from)
        };
        let mut direct_hits = 0;
        // Exact matches outrank all fuzzy hits. Defer the first candidates
        // while looking for those matches. Cap this buffer at 256 KiB on
        // 64-bit desktops, scoring further candidates as they arrive.
        const DEFER: usize = 16_384;
        let mut pending = Vec::new();
        let finder = memchr::memmem::Finder::new(self.name.as_bytes());
        for (i, (group, row)) in records.enumerate() {
            if i % 2048 == 0 && stale() {
                return vec![];
            }
            if row.mask & self.mask != self.mask {
                continue;
            }
            let name = row.folded();
            let alias = if ascii && !self.quoted {
                row.alias()
            } else {
                None
            };
            let direct = self
                .direct(name, &finder)
                .or_else(|| self.direct(alias?, &finder).map(|s| s - 10_000));
            if let Some(score) = direct {
                direct_hits += usize::from(add(Hit { group, row, score }));
            } else if !self.quoted && self.name.len() > 1 && direct_hits < limit {
                if ascii && name.is_ascii() {
                    let mut bytes = name.bytes();
                    if !self.name.bytes().all(|b| bytes.any(|v| v == b)) {
                        continue;
                    }
                }
                if pending.len() < DEFER {
                    pending.push((group, row));
                } else if let Some(score) = score_fuzzy(row) {
                    add(Hit { group, row, score });
                }
            }
        }
        if direct_hits < limit {
            for (i, (group, row)) in pending.into_iter().enumerate() {
                if i % 2048 == 0 && stale() {
                    return vec![];
                }
                if let Some(score) = score_fuzzy(row) {
                    add(Hit { group, row, score });
                }
            }
        }
        results.sort_unstable_by(compare_hits);
        results.truncate(limit);
        results
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn names<'a>(data: &'a [Record], query: &str) -> Vec<&'a str> {
        Query::parse(query)
            .unwrap()
            .best(data.iter().map(|e| (0, e)), 60, || false)
            .iter()
            .map(|e| e.row.name())
            .collect()
    }

    #[test]
    fn direct_spellings_beat_latin_aliases_and_original_paths_survive() {
        let rows = [
            "/Ảnh.jpg",
            "/Anh.jpg",
            "/A\u{309}nh.txt",
            "/Huỳnh Đăng.txt",
            "/日本語.png",
            "/Café.txt",
        ]
        .map(|s| Record::new(s.into(), Some(1), None));
        let plain = names(&rows, "Anh");
        assert_eq!(plain[0], "Anh.jpg");
        assert!(plain.contains(&"Ảnh.jpg") && plain.contains(&"A\u{309}nh.txt"));
        assert_eq!(names(&rows, r#""Anh""#), ["Anh.jpg"]);
        assert_eq!(names(&rows, "Ảnh").len(), 2);
        assert_eq!(names(&rows, "dang"), ["Huỳnh Đăng.txt"]);
        assert_eq!(names(&rows, "huynh dang"), ["Huỳnh Đăng.txt"]);
        assert_eq!(names(&rows, "日本"), ["日本語.png"]);
        assert_eq!(names(&rows, "cafe"), ["Café.txt"]);
        assert_eq!(rows[2].path.as_ref(), "/A\u{309}nh.txt");
    }

    #[test]
    fn bounded_selection_matches_a_full_ranking_with_unicode_and_ties() {
        let rows = (0..491)
            .map(|i| {
                let n = i * 149 % 491;
                let prefix = [
                    "photo",
                    "PHOTO",
                    "ảnh",
                    "Ảnh",
                    "Đăng",
                    "pic-other",
                    "thuộc",
                    "PHÓTỐ",
                    "Café",
                    "Photo",
                    "東京",
                    "São Paulo",
                    "Jørn",
                    "kK",
                ][n % 14];
                Record::new(
                    format!("/some/path/{prefix}_{n:04}.jpg"),
                    Some(n as u64),
                    None,
                )
            })
            .collect::<Vec<_>>();
        let arena = Arena::from(rows);
        for term in [
            "e",
            "ph",
            "photo",
            "*.jpg",
            "jpg",
            "pht",
            "ht",
            "anh",
            "ảnh",
            "dang",
            "dang 01",
            "cafe",
            "jorn",
            "foo",
            "k",
            "東京",
            "jpg size:>100",
        ] {
            let mut q = Query::parse(term).unwrap();
            let mask = q.mask;
            q.mask = 0;
            let all = q.best(arena.iter().map(|r| (0, r)), 500, || false);
            q.mask = mask;
            for limit in [1, 2, 3, 30, 60, 100] {
                let fast = q.best(arena.candidates(&q).map(|r| (0, r)), limit, || false);
                let keys = |hit: &Hit<'_>| (hit.row.size, hit.score);
                assert_eq!(
                    fast.iter().map(keys).collect::<Vec<_>>(),
                    all.iter().take(limit).map(keys).collect::<Vec<_>>(),
                    "{term} at {limit}"
                );
            }
        }
    }

    #[test]
    fn numbered_names_have_the_same_score_as_individual_nucleo_calls() {
        let files = (0..3000)
            .map(|n| match n % 6 {
                0 => format!("IMG_{n:06}.jpg"),
                1 => format!("photos-{n:03}-edit.CR3"),
                2 => format!("shot{n}IMG-{n}.DNG"),
                3 => format!("Shots/Ảnh_{n:06}.jpg"),
                4 => format!("IMG_1234_{n}.jpg"),
                _ => format!("IMG_1234-{:05}.jpg", n * 199),
            })
            .collect::<Vec<_>>();
        for term in ["ig", "i2g", "sot", "pht", "jgp", "123", "Ản", "mg_"] {
            let mut scoring = FuzzyScores::new(term);
            let atom = Atom::new(
                term,
                CaseMatching::Ignore,
                Normalization::Smart,
                AtomKind::Fuzzy,
                false,
            );
            let mut matcher = Matcher::new(nucleo_matcher::Config::DEFAULT);
            let mut chars = vec![];
            for name in &files {
                assert_eq!(
                    scoring.score(name),
                    atom.score(Utf32Str::new(name, &mut chars), &mut matcher),
                    "{term} in {name}"
                );
            }
        }
    }

    #[test]
    fn a_late_direct_match_displaces_earlier_fuzzy_candidates() {
        let fuzzy = Record::new("/p-h-o-t-o.jpg".into(), Some(1), None);
        let exact = Record::new("/photo".into(), Some(1), None);
        let rows = std::iter::repeat_n((0, &fuzzy), 17000).chain([(0, &exact)]);
        let hits = Query::parse("photo").unwrap().best(rows, 1, || false);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].row.path.as_ref(), "/photo");
    }

    #[test]
    fn ranks_exact_prefix_infix_fuzzy_and_unicode() {
        let data = [
            "/MyPhoto.jpg",
            "/photo",
            "/p-h-o-t-o",
            "/Photo Shoot",
            "/Café.txt",
        ]
        .map(|s| Record::new(s.into(), Some(1), None));
        assert_eq!(
            names(&data, "photo"),
            ["photo", "Photo Shoot", "MyPhoto.jpg", "p-h-o-t-o"]
        );
        assert_eq!(names(&data, "cafe"), ["Café.txt"]);
        assert!(Query::parse("photo")
            .unwrap()
            .best(data.iter().map(|v| (0, v)), 4, || true)
            .is_empty());
    }
    #[test]
    fn quoted_phrases_keep_spaces_and_globs_are_alternatives() {
        let items = [
            "/Blue sky.jpg",
            "/blue-sky.png",
            "/blue sky.tiff",
            "/notes.txt",
        ]
        .map(|s| Record::new(s.into(), Some(12), None));
        assert_eq!(names(&items, r#""Blue sky" ext:jpg,png"#), ["Blue sky.jpg"]);
        assert_eq!(
            names(&items, "*.png *.jpg"),
            ["Blue sky.jpg", "blue-sky.png"]
        );
        let q = Query::parse(r#"content:"Blue sky" notes ext:txt"#).unwrap();
        assert_eq!(q.content.as_deref(), Some("blue sky"));
        assert_eq!(q.name, "notes");
        assert_eq!(
            Query::parse(r#"content:"Blue sk"#)
                .unwrap()
                .content
                .as_deref(),
            Some("blue sk")
        );
    }

    #[test]
    fn sizes_globs_and_dates() {
        let files = vec![
            Record::new("/file.PNG".into(), Some(3000), Some(0)),
            Record::new("/Photos".into(), None, None),
        ];
        assert_eq!(
            names(&files, "*.png size:>1kb after:1970-01-01"),
            ["file.PNG"]
        );
        assert_eq!(names(&files, "type:folder"), ["Photos"]);
        assert_eq!(names(&files, "ext:jpg,png size:<1mb"), ["file.PNG"]);
        assert!(Query::parse("after:2026-02-29").is_err());
        assert!(names(&files, "before:1969-12-31").is_empty());
    }
    #[test]
    #[ignore = "Run explicitly with --profile search-check"]
    fn large_arena_latency() {
        let files = (0..500_000)
            .map(|n| {
                Record::new(
                    format!("D:\\album\\event_{}_photo_{n:06}.jpg", n / 500),
                    Some(78234),
                    None,
                )
            })
            .collect::<Vec<_>>();
        let arena = Arena::from(files);
        for term in [
            "photo_123456",
            "p123456",
            "doesnotexist",
            "photo",
            "phto",
            "*.jpg",
            "type:file",
        ] {
            let mut times = vec![];
            for _ in 0..9 {
                let start = std::time::Instant::now();
                let q = Query::parse(std::hint::black_box(term)).unwrap();
                let list = q.best(
                    arena.ranked_candidates(&q, true).map(|row| (0, row)),
                    60,
                    || false,
                );
                times.push(start.elapsed().as_micros());
                assert_eq!(list.is_empty(), term == "doesnotexist");
            }
            times.sort_unstable();
            println!(
                "500,000 names • {term} • median {} µs, range {}–{}",
                times[4], times[0], times[8]
            );
        }
    }
    #[test]
    #[ignore = "Run explicitly with --profile search-check"]
    fn indexed_names_latency() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../../src-tauri/src/db/index.sql"))
            .unwrap();
        db.execute_batch("INSERT INTO roots(id,uri_json,kind,label) VALUES(1,'{}','local','Fixture');WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<50001) INSERT INTO entries(root_id,parent_path,path,name,is_dir,size) SELECT 1,'/test',printf('/test/landscape_%06d.raw',i),printf('landscape_%06d.raw',i),0,99 FROM n;").unwrap();
        let data = db
            .prepare("SELECT path,size FROM entries")
            .unwrap()
            .query_map([], |r| {
                Ok(Record::new(
                    r.get(0)?,
                    r.get::<_, Option<i64>>(1)?.map(|s| s as u64),
                    None,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(data.len(), 50001);
        let mut medians = vec![];
        for word in [
            "landscape_039999.raw",
            "landscape_03",
            "e_0321",
            "lscp39999",
            "zzz-no-such",
        ] {
            let mut times = vec![];
            for _ in 0..15 {
                let start = std::time::Instant::now();
                let hits = names(&data, std::hint::black_box(word));
                times.push(start.elapsed().as_micros());
                if word != "zzz-no-such" {
                    assert!(!hits.is_empty());
                }
            }
            times.sort_unstable();
            println!(
                "50,001 entries • {word} • median {} µs • p93 {} µs",
                times[7], times[13]
            );
            medians.push(times[7]);
        }
        assert!(medians.into_iter().all(|t| t < 20_000));
    }
}
