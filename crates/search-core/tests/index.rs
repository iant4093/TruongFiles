use truongfiles_search::{Arena, Query, Record};

#[test]
fn candidate_index_preserves_rankings_across_boundaries_and_updates() {
    let mut records: Vec<Record> = (0..201)
        .map(|n| {
            Record::new(
                format!("C:\\Projects\\Alpha-{n:03}.txt"),
                Some(400 + n),
                Some(0),
            )
        })
        .collect();
    for (i, name) in [
        (0, "a.txt"),
        (63, "PEACH-64"),
        (64, "Café.txt"),
        (127, "house"),
        (128, "a.010"),
        (200, "Foo Bar 2.txt"),
    ] {
        records[i] = Record::new(format!("C:\\Projects\\{name}"), Some(27), None);
    }
    let mut arena = Arena::from(records);
    for round in 0..2 {
        for term in [
            "é",
            "txt",
            "a0",
            "alpha-001",
            "peach",
            "cafe",
            "foo bar",
            "a.01",
            "p64",
            "ext:txt",
            "*.txt size:<430",
            "type:folder",
            "0",
            "bar foo",
            "001",
            "",
        ] {
            let query = Query::parse(term).unwrap();
            let basic = query.best(arena.iter().map(|r| (0, r)), 500, || false);
            let fast = query.best(arena.candidates(&query).map(|r| (0, r)), 500, || false);
            assert_eq!(basic.len(), fast.len(), "{round} {term}");
            for (a, b) in basic.into_iter().zip(fast) {
                assert_eq!(
                    (a.row.name(), a.score),
                    (b.row.name(), b.score),
                    "{round} {term}"
                );
            }
        }
        let removed = arena
            .iter()
            .filter(|r| r.name().starts_with("Alpha-1"))
            .map(|r| r.path.to_string())
            .collect::<Vec<_>>();
        arena.update_paths(
            &removed,
            vec![Record::new("C:\\Projects\\New Folder".into(), None, None)],
        );
    }
}

#[test]
fn subtree_ranges_respect_separators_duplicates_and_unicode() {
    for separator in ['/', '\\'] {
        let root = format!("root{separator}Ảnh");
        let child = format!("{root}{separator}nested{separator}a.png");
        let sibling = format!("{root}-old{separator}b.png");
        let mut index = Arena::tracked(vec![
            Record::new(child.clone(), Some(1), None),
            Record::new(root.clone(), None, None),
            Record::new(sibling.clone(), Some(3), None),
            Record::new(child.clone(), Some(2), None),
        ]);
        assert_eq!(index.len(), 3);
        assert_eq!(
            index
                .iter()
                .find(|r| r.path.as_ref() == child)
                .unwrap()
                .size,
            Some(2)
        );
        let mut gone = vec![];
        index.subtree(&root, separator, &mut gone);
        assert_eq!(gone, vec![root, child]);
        index.update_paths(&gone, vec![]);
        index.update_paths(&gone, vec![]);
        assert_eq!(index.len(), 1);
        assert_eq!(index[0].path.as_ref(), sibling);
    }
}

#[test]
fn incremental_edits_keep_every_mask_and_path_slot_in_sync_with_a_full_scan() {
    use std::collections::BTreeMap;
    let mut all = BTreeMap::<String, Record>::new();
    let mut arena = Arena::tracked(Vec::new());
    let check = |arena: &Arena, all: &BTreeMap<String, Record>| {
        assert_eq!(arena.len(), all.len());
        for row in arena.iter() {
            assert_eq!(row.size, all[row.path.as_ref()].size);
        }
        for term in [
            "img",
            "23",
            "png",
            "新",
            "57",
            "q",
            "ext:jpg",
            "*",
            "type:file",
            "a8",
        ] {
            let query = Query::parse(term).unwrap();
            let basic = query.best(all.values().map(|r| (0, r)), 500, || false);
            let fast = query.best(arena.candidates(&query).map(|r| (0, r)), 500, || false);
            let actual = fast
                .iter()
                .map(|h| (&h.row.path, h.score))
                .collect::<Vec<_>>();
            let expected = basic
                .iter()
                .map(|h| (&h.row.path, h.score))
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "{term} at {} entries", all.len());
        }
    };
    for (round, limit) in [1, 63, 64, 65, 191, 192, 193, 258, 128, 129, 63, 0, 67]
        .into_iter()
        .enumerate()
    {
        let mut removed = vec![];
        for path in all.keys().step_by(3).cloned().collect::<Vec<_>>() {
            arena.subtree(&path, '/', &mut removed);
            all.remove(&path);
        }
        let extra = all.len().saturating_sub(limit);
        for path in all.keys().take(extra).cloned().collect::<Vec<_>>() {
            removed.push(path.clone());
            all.remove(&path);
        }
        let mut incoming = vec![];
        for i in 0..limit - all.len() {
            let tag = ["IMG", "新", "alpha", "q", "123"][i % 5];
            let ext = if i % 2 == 0 { "png" } else { "jpg" };
            let path = format!("/photos/{round}/{tag}_{round}_{i}.{ext}");
            let row = Record::new(path.clone(), Some(i as u64), Some(1));
            all.insert(path, row.clone());
            incoming.push(row);
        }
        if let Some(row) = all.values_mut().next() {
            row.size = Some(round as u64 + 1234);
            incoming.push(row.clone());
        }
        arena.update_paths(&removed, incoming);
        check(&arena, &all);
    }
}

#[test]
fn repeated_sequences_keep_the_exact_rank_and_fall_back_for_scopes_and_filters() {
    let make = |n: usize| {
        let name = match n % 6 {
            0 => format!("Ảnh_{n:06}.jpg"),
            1 => format!("sHaRe_99999999999999999999_{n:06}.csv"),
            2 => format!("share_{n:06}.csv"),
            3 => format!("PHOTO_000000001_{n:06}.CR3"),
            4 => "PHOTO.CR3".to_string(),
            _ => format!("album_{n:06}"),
        };
        Record::new(
            format!("/set/{:05}/{name}", n % 19001),
            (n % 6 != 5).then_some(n as u64),
            Some(1_722_470_400_000 + n as i64 * 60000),
        )
    };
    let mut data = Arena::tracked((0..18_001).rev().map(make).collect());
    let check = |arena: &Arena| {
        for term in [
            "photo",
            "phto",
            "*.jpg",
            "*.cr3",
            "ext:cr3,txt",
            "ext:jpg,csv",
            "type:file",
            "type:folder",
            "\"share\"",
            "share*",
            "anh",
            "ảnh",
            "e",
            "ph o",
            "PHO_016",
            "photo*2*",
            "s?r*.csv",
            "before:2024-08-01",
            "after:2024-08-06",
            "after:2026-01-01",
            "size:>9k",
            "size:>1gb",
            "size:<100",
            "size:>1k size:<12k after:2024-08-05",
            "ext:cr3",
            "*.cr3",
            "*.*g",
            "*.???",
            "*h?re*",
            "*1*",
            "*3*",
            "photo_0*",
            "*0001.jpg",
            "*[_-]*",
            "ext:jpg,cr3 size:>9k",
        ] {
            let q = Query::parse(term).unwrap();
            for cap in [1, 120, 500] {
                let ranked = |prune| {
                    q.best(
                        arena.ranked_candidates(&q, prune).map(|r| (0, r)),
                        cap,
                        || false,
                    )
                    .into_iter()
                    .map(|hit| (hit.score, hit.row.path.clone()))
                    .collect::<Vec<_>>()
                };
                assert_eq!(ranked(true), ranked(false), "{term} limited to {cap}");
            }
        }
    };
    let broad = Query::parse("type:file").unwrap();
    assert!(data.ranked_candidates(&broad, true).count() < data.len() / 2);
    assert_eq!(data.ranked_candidates(&broad, false).count(), data.len());
    for term in ["photo_000033", "content:summer"] {
        let q = Query::parse(term).unwrap();
        assert_eq!(
            data.ranked_candidates(&q, true).count(),
            data.candidates(&q).count()
        );
    }
    check(&data);
    let removed = (0..261)
        .map(|n| make(n * 43).path.to_string())
        .collect::<Vec<_>>();
    let mut changed = make(393);
    changed.size = None;
    let mut newer = make(17203);
    newer.size = Some(2_000_000_000);
    newer.modified = Some(1_810_000_000_000);
    data.update_paths(
        &removed,
        (20_000..20_417).map(make).chain([changed, newer]).collect(),
    );
    check(&data);
    let removed = data
        .iter()
        .filter(|e| e.name().starts_with("sHaRe_"))
        .map(|r| r.path.to_string())
        .collect::<Vec<_>>();
    data.update_paths(&removed, vec![]);
    check(&data);
    assert!(data.ranked_candidates(&broad, true).count() < data.len());
    let stale = data
        .iter()
        .skip(7)
        .map(|r| r.path.to_string())
        .collect::<Vec<_>>();
    data.update_paths(&stale, vec![make(60001)]);
    check(&data);
}

#[test]
fn broad_wildcards_test_each_number_and_sparse_patterns_revert_to_full_membership() {
    let make = |n: usize| {
        Record::new(
            format!("/album/{:05}/picture_{n:06}.jpg", n % 17),
            Some(n as u64 + 1),
            Some(1_722_470_400_000 + n as i64 * 60000),
        )
    };
    let mut arena = Arena::tracked((0..24_000).rev().map(make).collect());
    for term in ["*0*", "*[_-]*", "picture_0*", "*1*", "pctr *1*"] {
        let query = Query::parse(term).unwrap();
        assert_eq!(arena.ranked_candidates(&query, true).count(), 500, "{term}");
    }
    let sparse = Query::parse("*99999*").unwrap();
    assert_eq!(arena.ranked_candidates(&sparse, true).count(), arena.len());
    let compare = |arena: &Arena| {
        for term in [
            "*0*",
            "*[_-]*",
            "*1*",
            "picture_0*",
            "*9.jpg",
            "pctr *1*",
            "*[12]* size:>6400",
            "picture_?0* after:2024-08-06",
            "*[!1]2*.jpg",
            "*7.jpg *3.jpg",
            "picture_00000*",
            "*99999*",
            "*23?9*",
            "*23* type:folder",
            "*1* ext:txt",
            "picture_002* size:<2k",
        ] {
            let q = Query::parse(term).unwrap();
            for cap in [1, 100, 500] {
                let rank = |prune| {
                    q.best(
                        arena.ranked_candidates(&q, prune).map(|r| (0, r)),
                        cap,
                        || false,
                    )
                    .into_iter()
                    .map(|h| (h.row.path.clone(), h.score))
                    .collect::<Vec<_>>()
                };
                assert_eq!(rank(true), rank(false), "{term} at {cap}");
            }
        }
    };
    compare(&arena);
    let old = (0..520)
        .map(|n| make(n).path.to_string())
        .collect::<Vec<_>>();
    let mut changed = make(700);
    changed.size = Some(70_000);
    arena.update_paths(&old, vec![make(10), make(24003), changed]);
    compare(&arena);
}
