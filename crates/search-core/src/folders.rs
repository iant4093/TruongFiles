//! A folder-scoped search uses one bit per indexed path. Reuse the two
//! most recent folders (one per pane) and invalidate both on a watcher edit.
use super::Arena;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(super) struct Folders(Mutex<VecDeque<(String, Arc<[u64]>)>>);

impl Folders {
    pub(super) fn reset(&mut self) {
        self.0.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
    }
    pub(super) fn membership(
        &self,
        rows: &Arena,
        prefix: &str,
        stale: impl Fn() -> bool,
    ) -> Arc<[u64]> {
        debug_assert!(prefix.ends_with(['/', '\\']));
        {
            let mut recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(i) = recent.iter().position(|(key, _)| key == prefix) {
                recent.swap(0, i);
                return recent[0].1.clone();
            }
        }

        // Compute outside the mutex. The caller holds a shared arena read
        // guard, so the slot numbers remain valid throughout this ranking.
        let mut bits = vec![0u64; rows.len().div_ceil(64)];
        if let Some(positions) = &rows.positions {
            use std::ops::Bound::{Included, Unbounded};
            for (n, (path, &index)) in positions
                .range::<str, _>((Included(prefix), Unbounded))
                .enumerate()
            {
                if n % 2048 == 0 && stale() {
                    return Arc::from([]);
                }
                if !path.starts_with(prefix) {
                    break;
                }
                bits[index / 64] |= 1 << (index % 64);
            }
        } else {
            for (i, row) in rows.iter().enumerate() {
                if i % 2048 == 0 && stale() {
                    return Arc::from([]);
                }
                if row.path.starts_with(prefix) {
                    bits[i / 64] |= 1 << (i % 64);
                }
            }
        }
        let bits: Arc<[u64]> = bits.into();
        let mut recent = self.0.lock().unwrap_or_else(|e| e.into_inner());
        recent.retain(|(key, _)| key != prefix);
        recent.push_front((prefix.to_owned(), bits.clone()));
        recent.truncate(2);
        bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Query, Record};

    fn hits(arena: &Arena, term: &str, prefix: &str, slow: bool, stale: bool) -> Vec<String> {
        let q = Query::parse(term).unwrap();
        let candidates = arena.ranked_paths(&q, false, (!slow).then_some(prefix), || stale);
        q.best(
            candidates
                .filter(|row| !slow || row.path.starts_with(prefix))
                .map(|row| (0, row)),
            100,
            || false,
        )
        .into_iter()
        .map(|hit| hit.row.path.to_string())
        .collect()
    }

    #[test]
    fn filtering_agrees_with_direct_paths_after_slot_changes_and_eviction() {
        let rows: Vec<_> = (0..777)
            .map(|i| {
                let folder = ["2024", "2024-old", "2024/sub", "2025", "Ảnh"][i % 5];
                Record::new(
                    format!("/test/{folder}/photo_{i:04}.jpg"),
                    Some(i as u64),
                    Some(100),
                )
            })
            .collect();
        for mut arena in [Arena::from(rows.clone()), Arena::tracked(rows)] {
            assert!(hits(&arena, "photo", "/test/2024/", false, true).is_empty());
            for step in 0..3 {
                for prefix in [
                    "/test/2024/",
                    "/test/2024-old/",
                    "/test/Ảnh/",
                    "/missing/",
                    "/test/2024/sub/",
                ] {
                    for name in [
                        "photo",
                        "ext:jpg",
                        "o_00",
                        "p4",
                        "type:file size:>300",
                        "new",
                    ] {
                        let expected = hits(&arena, name, prefix, true, false);
                        assert_eq!(hits(&arena, name, prefix, false, false), expected);
                    }
                }
                assert!(arena.folders.0.lock().unwrap().len() <= 2);
                let removed = arena
                    .iter()
                    .step_by(9)
                    .map(|r| r.path.to_string())
                    .collect::<Vec<_>>();
                let new = Record::new(format!("/test/2024/sub/new_{step}.jpg"), Some(10), None);
                arena.update_paths(&removed, vec![new]);
                assert!(arena.folders.0.lock().unwrap().is_empty());
                assert!(!hits(&arena, "new", "/test/2024/sub/", false, false).is_empty());
            }
        }
    }

    #[test]
    #[ignore = "Run explicitly with --profile search-check"]
    fn nested_folder_latency() {
        let rows = (0..500_000)
            .map(|n| {
                Record::new(
                    format!("/test/set_{:03}/photo_{n:06}.jpg", n / 1000),
                    Some(5),
                    None,
                )
            })
            .collect();
        let arena = Arena::tracked(rows);
        let prefix = "/test/set_285/";
        let mut direct = vec![];
        let mut cached = vec![];
        for i in 0..11 {
            let word = if i % 2 == 0 { "photo" } else { "ext:jpg" };
            let start = std::time::Instant::now();
            let expected = hits(&arena, word, prefix, true, false);
            direct.push(start.elapsed().as_micros());
            assert_eq!(expected.len(), 100);
            let start = std::time::Instant::now();
            let found = hits(&arena, word, prefix, false, false);
            cached.push(start.elapsed().as_micros());
            assert_eq!(found, expected);
        }
        let first = cached[0];
        direct.sort_unstable();
        cached.sort_unstable();
        println!("1,000 children in 500,000 names • direct median {} µs • scoped median {} µs • first {} µs", direct[5], cached[5], first);
    }
}
