//! Limit repeated work on numbered sequences and duplicate names. This
//! only affects a top-k search over a complete root. A scoped search, a
//! content filter or numeric scoring term keeps the full membership columns.
use super::{NamePattern, Query, Record, MAX_RESULTS};
use std::collections::HashMap;

const SAMPLE: usize = 8192;

#[derive(Default)]
pub(super) struct Series {
    grouped: Vec<u64>,
    order: Vec<Group>,
}

// Use exact original bytes except for the values of ASCII digits. Case and
// the positions of digits matter to Nucleo. Restrict this to the same ASCII
// inputs for which the scorer safely reuses a previous score.
fn key<'a>(row: &Record, scratch: &'a mut [u8; 257]) -> Option<&'a [u8]> {
    let name = row.name();
    if name.len() > 256 || !row.alias().unwrap_or(name).is_ascii() {
        return None;
    }
    scratch[0] = u8::from(row.size.is_some());
    let output = &mut scratch[1..1 + name.len()];
    output.copy_from_slice(name.as_bytes());
    // Keep literal extensions including digits (.CR3, .mp4, .7z). Query
    // filters can then accept or reject a complete group from one name.
    let stem = name.rfind('.').unwrap_or(name.len());
    for b in &mut output[..stem] {
        if b.is_ascii_digit() {
            *b = b'0';
        }
    }
    Some(&scratch[..1 + name.len()])
}

// Within a group all digits occur at identical byte positions. Compare a
// compact prefix before dereferencing a path in the sort loop. Nineteen
// digits fit in u64. Ties, even for longer names, use the full ordering.
fn prefix(name: &str) -> u64 {
    name.bytes()
        .filter(u8::is_ascii_digit)
        .take(19)
        .fold(0, |n, b| n * 10 + u64::from(b - b'0'))
}

fn uniform_patterns(q: &Query) -> bool {
    let no_digits = |s: &str| !s.bytes().any(|b| b.is_ascii_digit());
    q.patterns.iter().all(|p| match p {
        NamePattern::Prefix(s) => no_digits(s),
        NamePattern::Suffix(s) => {
            no_digits(s) || s.strip_prefix('.').is_some_and(|ext| !ext.contains('.'))
        }
        // A glob made only of letters, separators and wildcards
        // cannot distinguish two ASCII digits at the same position.
        NamePattern::Glob(matcher) => matcher.glob().glob().bytes().all(|b| {
            b.is_ascii_alphabetic() || matches!(b, b'*' | b'?' | b'.' | b'-' | b'_' | b' ')
        }),
    })
}
const BLOCK: usize = 512;
const MAX_PATTERN_PROBES: usize = 8192;

struct Group {
    indices: Box<[u32]>,
    ranges: Box<[Range]>,
}

struct Range {
    small: u64,
    large: u64,
    early: i64,
    late: i64,
}
impl Range {
    fn new(indices: &[u32], rows: &[Record]) -> Self {
        let mut r = Self {
            small: u64::MAX,
            large: 0,
            early: i64::MAX,
            late: i64::MIN,
        };
        for &i in indices {
            let row = &rows[i as usize];
            if let Some(size) = row.size {
                r.small = r.small.min(size);
                r.large = r.large.max(size);
            }
            if let Some(date) = row.modified {
                r.early = r.early.min(date);
                r.late = r.late.max(date);
            }
        }
        r
    }
    fn excluded(&self, q: &Query) -> bool {
        q.min.is_some_and(|min| self.large <= min)
            || q.max.is_some_and(|max| self.small >= max)
            || q.after.is_some_and(|after| self.late < after)
            || q.before.is_some_and(|before| self.early >= before)
    }
}

fn bit(index: usize) -> u64 {
    1 << (index % 64)
}
impl Series {
    pub(super) fn build(rows: &[Record]) -> Self {
        // Sample for common patterns first. Unique names must not require
        // a second entry per path or a permanent hash table.
        if rows.len() < SAMPLE || rows.len() > u32::MAX as usize {
            return Self::default();
        }
        let step = rows.len().div_ceil(SAMPLE);
        let mut scratch = [0u8; 257];
        let mut counts = HashMap::<Vec<u8>, usize>::new();
        // Rotate through each sampling block. A fixed stride could miss
        // every second type of file in an alternating RAW/JPEG library.
        for (i, block) in rows.chunks(step).enumerate() {
            let row = &block[i % block.len()];
            let Some(k) = key(row, &mut scratch) else {
                continue;
            };
            if let Some(count) = counts.get_mut(k) {
                *count += 1;
            } else {
                counts.insert(k.to_vec(), 1);
            }
        }
        let mut groups: HashMap<_, _> = counts
            .into_iter()
            .filter(|(_, count)| *count >= (MAX_RESULTS / step / 2).max(2))
            .map(|(k, _)| (k, Vec::<(u64, u32)>::new()))
            .collect();
        if groups.is_empty() {
            return Self::default();
        }
        for (index, row) in rows.iter().enumerate() {
            if let Some(list) = key(row, &mut scratch).and_then(|k| groups.get_mut(k)) {
                list.push((prefix(row.name()), index as u32));
            }
        }
        let mut result = Self::default();
        for mut group in groups.into_values().filter(|g| g.len() > MAX_RESULTS) {
            if result.grouped.is_empty() {
                result.grouped = vec![0; rows.len().div_ceil(64)];
            }
            // Every eligible entry in this group has the same score and
            // name length. Preserve the two remaining ranking tie breaks.
            group.sort_unstable_by(|&(pa, a), &(pb, b)| {
                pa.cmp(&pb).then_with(|| {
                    let (a, b) = (&rows[a as usize], &rows[b as usize]);
                    a.folded().cmp(b.folded()).then_with(|| a.path.cmp(&b.path))
                })
            });
            let group: Vec<u32> = group.into_iter().map(|(_, i)| i).collect();
            for &row in &group {
                result.grouped[row as usize / 64] |= bit(row as usize);
            }
            let ranges = group
                .chunks(BLOCK)
                .map(|chunk| Range::new(chunk, rows))
                .collect();
            result.order.push(Group {
                indices: group.into_boxed_slice(),
                ranges,
            });
        }
        result
    }

    pub(super) fn suppressed(&self, query: &Query, rows: &[Record]) -> Vec<u64> {
        if self.grouped.is_empty()
            || !query.name.is_ascii()
            || query.name.bytes().any(|b| b.is_ascii_digit())
            || query.content.is_some()
        {
            return Vec::new();
        }
        let mut skip = self.grouped.clone();
        let uniform = uniform_patterns(query);
        // The score is fixed within a series, even when a wildcard can
        // distinguish its numbers. Test such patterns in tie-break order
        // and stop at the same result cap. For a sparse match, bound this
        // extra work and fall back to the ordinary candidate iterator.
        let mut probes = MAX_PATTERN_PROBES;
        for group in &self.order {
            // A watcher may have removed or replaced entries. Never index
            // a stale slot without checking its still-grouped bit first.
            let Some(&head) = group.indices.iter().find(|&&v| {
                let i = v as usize;
                skip[i / 64] & bit(i) != 0
            }) else {
                continue;
            };
            let row = &rows[head as usize];
            if query
                .folder
                .is_some_and(|folder| row.size.is_none() != folder)
                || (uniform && (query.mask & row.mask != query.mask || !query.name_filter(row)))
            {
                continue;
            }
            let mut kept = 0;
            'blocks: for (block, range) in group.indices.chunks(BLOCK).zip(&group.ranges) {
                if range.excluded(query) {
                    continue;
                }
                for &index in block {
                    let i = index as usize;
                    let bit = bit(i);
                    if skip[i / 64] & bit != 0 && query.metadata_filter(&rows[i]) {
                        if !uniform {
                            if probes == 0 {
                                return Vec::new();
                            }
                            probes -= 1;
                            let row = &rows[i];
                            if query.mask & row.mask != query.mask || !query.name_filter(row) {
                                continue;
                            }
                        }
                        skip[i / 64] &= !bit;
                        kept += 1;
                        if kept == MAX_RESULTS {
                            break 'blocks;
                        }
                    }
                }
            }
        }
        skip
    }

    // Removed, newly inserted and swap-moved entries no longer take part
    // in a precomputed order. They always go through the full matcher.
    pub(super) fn remove(&mut self, at: usize, last: usize) {
        for index in [at, last] {
            if let Some(word) = self.grouped.get_mut(index / 64) {
                *word &= !bit(index);
            }
        }
    }
}
