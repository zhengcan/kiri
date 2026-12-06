//! Pure classification of a layer's file changes and folding of uniform
//! directories for display.

use std::collections::BTreeMap;

use crate::layerindex::{Entry, LayerIndex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Changed,
    Added,
    Modified,
    Removed,
    Meta,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub size: u64,
    pub status: Status,
    pub dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: String,
    pub size: u64,
    pub status: Status,
    pub folded: bool,
    pub count: u64,
}

pub fn quick(layer: &LayerIndex) -> Vec<Change> {
    layer
        .entries
        .iter()
        .map(|e| Change {
            path: e.path.clone(),
            size: e.size,
            dir: e.dir,
            status: if e.whiteout {
                Status::Removed
            } else if e.dir {
                Status::Meta
            } else {
                Status::Changed
            },
        })
        .collect()
}

type Merged = BTreeMap<String, (u64, bool)>;

/// Removes `path` and everything under `path/`, returning what was removed.
fn remove_prefix(set: &mut Merged, path: &str, include_self: bool) -> Vec<(String, u64, bool)> {
    let dir = format!("{path}/");
    let mut keys: Vec<String> = set
        .range(dir.clone()..)
        .take_while(|(k, _)| k.starts_with(&dir))
        .map(|(k, _)| k.clone())
        .collect();
    if include_self && set.contains_key(path) {
        keys.push(path.to_string());
    }
    keys.into_iter()
        .map(|k| {
            let (size, dir) = set.remove(&k).unwrap_or((0, false));
            (k, size, dir)
        })
        .collect()
}

fn apply(set: &mut Merged, e: &Entry) -> Vec<(String, u64, bool)> {
    if e.whiteout {
        remove_prefix(set, &e.path, true)
    } else if e.opaque {
        remove_prefix(set, &e.path, false)
    } else {
        set.insert(e.path.clone(), (e.size, e.dir));
        Vec::new()
    }
}

pub fn classify(lower: &[&LayerIndex], layer: &LayerIndex) -> Vec<Change> {
    let mut merged = Merged::new();
    for l in lower {
        for e in &l.entries {
            apply(&mut merged, e);
        }
    }
    let mut out = Vec::new();
    for e in layer.entries.iter().filter(|e| e.whiteout || e.opaque) {
        for (path, size, dir) in apply(&mut merged, e) {
            out.push(Change { path, size, status: Status::Removed, dir });
        }
    }
    for e in layer.entries.iter().filter(|e| !e.whiteout) {
        let status = match merged.get(&e.path) {
            Some(_) if e.dir => Status::Meta,
            Some(_) => Status::Modified,
            None => Status::Added,
        };
        out.push(Change { path: e.path.clone(), size: e.size, status, dir: e.dir });
    }
    out
}

struct Group {
    size: u64,
    count: u64,
    statuses: Vec<Status>,
    exact: Option<Status>,
    deeper: bool,
}

pub fn fold(changes: &[Change], prefix: &str) -> Vec<Row> {
    let base = if prefix.is_empty() { String::new() } else { format!("{prefix}/") };
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    let mut meta = Row {
        path: if prefix.is_empty() { "(metadata)".to_string() } else { format!("{prefix}/(metadata)") },
        size: 0,
        status: Status::Meta,
        folded: true,
        count: 0,
    };
    let mut meta_leaves: Vec<&Change> = Vec::new();
    for c in changes {
        let Some(rest) = c.path.strip_prefix(&base) else { continue };
        if rest.is_empty() {
            continue;
        }
        let (name, deeper) = match rest.split_once('/') {
            Some((n, _)) => (n, true),
            None => (rest, false),
        };
        if c.status == Status::Meta && !deeper {
            meta_leaves.push(c);
            continue;
        }
        let g = groups.entry(name.to_string()).or_insert(Group {
            size: 0,
            count: 0,
            statuses: Vec::new(),
            exact: None,
            deeper: false,
        });
        g.size += c.size;
        if !c.dir {
            g.count += 1;
        }
        if deeper {
            g.deeper = true;
            if c.status != Status::Meta && !g.statuses.contains(&c.status) {
                g.statuses.push(c.status);
            }
        } else {
            g.exact = Some(c.status);
            if c.status != Status::Meta && !g.statuses.contains(&c.status) {
                g.statuses.push(c.status);
            }
        }
    }
    let mut meta_seen = false;
    for c in meta_leaves {
        let name = &c.path[base.len()..];
        if groups.get(name).is_some_and(|g| g.deeper) {
            continue;
        }
        meta.size += c.size;
        if !c.dir {
            meta.count += 1;
        }
        meta_seen = true;
    }
    let mut rows = Vec::new();
    for (name, g) in groups {
        let path = format!("{base}{name}");
        let (status, folded) = match (g.deeper, g.statuses.as_slice()) {
            (false, _) => (g.exact.unwrap_or(Status::Changed), false),
            (true, []) => (Status::Meta, true),
            (true, [s]) => (*s, true),
            (true, _) => (g.exact.unwrap_or(Status::Modified), false),
        };
        rows.push(Row { path, size: g.size, status, folded, count: g.count });
    }
    if meta_seen {
        rows.push(meta);
    }
    rows.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, size: u64) -> Entry {
        Entry { path: path.into(), size, dir: false, whiteout: false, opaque: false }
    }
    fn d(path: &str) -> Entry {
        Entry { path: path.into(), size: 0, dir: true, whiteout: false, opaque: false }
    }
    fn wh(path: &str) -> Entry {
        Entry { path: path.into(), size: 0, dir: false, whiteout: true, opaque: false }
    }
    fn opq(path: &str) -> Entry {
        Entry { path: path.into(), size: 0, dir: true, whiteout: false, opaque: true }
    }
    fn idx(mut entries: Vec<Entry>) -> LayerIndex {
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        LayerIndex { entries }
    }
    fn ch(path: &str, size: u64, status: Status) -> Change {
        Change { path: path.into(), size, status, dir: false }
    }
    fn st(cs: &[Change], p: &str) -> Status {
        cs.iter().find(|c| c.path == p).unwrap().status
    }

    #[test]
    fn quick_marks_whiteout_removed() {
        let cs = quick(&idx(vec![f("a", 1), d("b"), wh("c")]));
        assert_eq!(st(&cs, "a"), Status::Changed);
        assert_eq!(st(&cs, "b"), Status::Meta);
        assert_eq!(st(&cs, "c"), Status::Removed);
    }

    #[test]
    fn classify_added_vs_modified() {
        let l = idx(vec![f("a", 1)]);
        let top = idx(vec![f("a", 2), f("b", 3)]);
        let cs = classify(&[&l], &top);
        assert_eq!(st(&cs, "a"), Status::Modified);
        assert_eq!(st(&cs, "b"), Status::Added);
    }

    #[test]
    fn classify_whiteout_dir_removes_all_below_with_sizes() {
        let l = idx(vec![d("x"), f("x/a", 5), f("x/b/c", 7), f("xy", 9)]);
        let top = idx(vec![wh("x")]);
        let cs = classify(&[&l], &top);
        assert_eq!(cs.len(), 3);
        assert!(cs.iter().all(|c| c.status == Status::Removed));
        assert_eq!(cs.iter().find(|c| c.path == "x/b/c").unwrap().size, 7);
        assert!(cs.iter().all(|c| c.path != "xy"));
    }

    #[test]
    fn classify_opaque_dir_removes_below_and_adds_new() {
        let l = idx(vec![d("x"), f("x/old", 5)]);
        let top = idx(vec![opq("x"), f("x/new", 2)]);
        let cs = classify(&[&l], &top);
        assert_eq!(st(&cs, "x/old"), Status::Removed);
        assert_eq!(st(&cs, "x/new"), Status::Added);
        assert_eq!(st(&cs, "x"), Status::Meta);
    }

    #[test]
    fn classify_dir_only_change_is_meta() {
        let l = idx(vec![d("x")]);
        let top = idx(vec![d("x"), d("y")]);
        let cs = classify(&[&l], &top);
        assert_eq!(st(&cs, "x"), Status::Meta);
        assert_eq!(st(&cs, "y"), Status::Added);
    }

    #[test]
    fn fold_collapses_uniform_dir() {
        let cs = vec![ch("a/x", 1, Status::Added), ch("a/y/z", 2, Status::Added)];
        let rows = fold(&cs, "");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0], Row { path: "a".into(), size: 3, status: Status::Added, folded: true, count: 2 });
    }

    #[test]
    fn fold_meta_dir_with_added_children_folds_as_added() {
        let cs = vec![
            Change { path: "a".into(), size: 0, status: Status::Meta, dir: true },
            ch("a/x", 1, Status::Added),
            ch("a/y", 2, Status::Added),
        ];
        let rows = fold(&cs, "");
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].status, rows[0].folded, rows[0].count), (Status::Added, true, 2));
    }

    #[test]
    fn fold_counts_files_only() {
        let dc = |p: &str| Change { path: p.into(), size: 0, status: Status::Added, dir: true };
        let cs = vec![
            dc("a"), dc("a/s1"), dc("a/s2"),
            ch("a/s1/f1", 1, Status::Added),
            ch("a/s1/f2", 1, Status::Added),
            ch("a/s2/f3", 1, Status::Added),
        ];
        let rows = fold(&cs, "");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].count, 3);
    }

    #[test]
    fn fold_keeps_mixed_dir_open() {
        let cs = vec![ch("a/x", 1, Status::Added), ch("a/y", 2, Status::Removed)];
        let rows = fold(&cs, "");
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].folded);
        let inner = fold(&cs, "a");
        assert_eq!(inner.len(), 2);
        assert_eq!(inner[0].path, "a/y");
    }

    #[test]
    fn fold_prefix_returns_next_level_only() {
        let cs = vec![
            ch("a/b/c", 1, Status::Added),
            ch("a/b/d", 2, Status::Removed),
            ch("a/e", 4, Status::Added),
            ch("z/q", 9, Status::Added),
        ];
        let rows = fold(&cs, "a");
        let paths: Vec<_> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, vec!["a/e", "a/b"]);
    }

    #[test]
    fn fold_groups_meta_and_sorts_by_size() {
        let cs = vec![
            ch("m1", 0, Status::Meta),
            ch("m2", 0, Status::Meta),
            ch("small", 1, Status::Added),
            ch("big", 10, Status::Added),
        ];
        let rows = fold(&cs, "");
        let paths: Vec<_> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, vec!["big", "small", "(metadata)"]);
        let m = rows.last().unwrap();
        assert!(m.folded && m.count == 2 && m.status == Status::Meta);
        let sub = fold(&[ch("p/m", 0, Status::Meta)], "p");
        assert_eq!(sub[0].path, "p/(metadata)");
    }
}
