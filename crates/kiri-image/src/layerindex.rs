//! Per-layer file index: every path a layer's tar lists, read from headers
//! only, cached on disk by layer digest.

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

use crate::diffid;
use crate::jsonfile::{self, Durable};
use crate::store::{Store, digest_hex};

const MAGIC: &[u8; 4] = b"KLI\0";
const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub dir: bool,
    pub whiteout: bool,
    pub opaque: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayerIndex {
    pub entries: Vec<Entry>,
}

fn normalize(raw: &str) -> String {
    let mut p = raw;
    loop {
        let rest = p.trim_start_matches('/');
        match rest.strip_prefix("./") {
            Some(r) => p = r,
            None => {
                p = rest;
                break;
            }
        }
    }
    p.trim_end_matches('/').to_string()
}

/// Lists the entries of the layer tar at `blob`, sorted by path; of
/// duplicate paths the last wins. Only headers are read.
pub fn build(blob: &Path) -> io::Result<LayerIndex> {
    let format = diffid::sniff(blob)?;
    let reader = kiri_zstd::tar_reader(format, BufReader::new(File::open(blob)?));
    let mut archive = tar::Archive::new(reader);
    let mut map: std::collections::BTreeMap<String, Entry> = std::collections::BTreeMap::new();
    for entry in archive.entries()? {
        let entry = entry?;
        let raw = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let path = normalize(&raw);
        if path.is_empty() {
            continue;
        }
        let (dir_part, name) = match path.rsplit_once('/') {
            Some((d, n)) => (d, n),
            None => ("", path.as_str()),
        };
        let join = |n: &str| if dir_part.is_empty() { n.to_string() } else { format!("{dir_part}/{n}") };
        let e = if name == ".wh..wh..opq" {
            Entry { path: dir_part.to_string(), size: 0, dir: true, whiteout: false, opaque: true }
        } else if let Some(target) = name.strip_prefix(".wh.") {
            Entry { path: join(target), size: 0, dir: false, whiteout: true, opaque: false }
        } else {
            let dir = entry.header().entry_type().is_dir();
            Entry { path, size: entry.header().size().unwrap_or(0), dir, whiteout: false, opaque: false }
        };
        let opaque = e.opaque || map.get(&e.path).is_some_and(|o| o.opaque);
        let mut e = match map.get(&e.path) {
            Some(old) if e.opaque && old.dir => old.clone(),
            _ => e,
        };
        e.opaque = opaque;
        map.insert(e.path.clone(), e);
    }
    Ok(LayerIndex { entries: map.into_values().collect() })
}

fn encode(version: u32, index: &LayerIndex) -> io::Result<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(MAGIC)?;
    gz.write_all(&version.to_le_bytes())?;
    gz.write_all(&(index.entries.len() as u64).to_le_bytes())?;
    for e in &index.entries {
        gz.write_all(&(e.path.len() as u32).to_le_bytes())?;
        gz.write_all(e.path.as_bytes())?;
        gz.write_all(&e.size.to_le_bytes())?;
        gz.write_all(&[u8::from(e.dir) | u8::from(e.whiteout) << 1 | u8::from(e.opaque) << 2])?;
    }
    gz.finish()
}

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "bad layer index")
}

fn decode(bytes: &[u8]) -> io::Result<LayerIndex> {
    let mut r = GzDecoder::new(bytes);
    let mut head = [0u8; 16];
    r.read_exact(&mut head)?;
    if &head[..4] != MAGIC || head[4..8] != VERSION.to_le_bytes() {
        return Err(bad());
    }
    let count = u64::from_le_bytes(head[8..16].try_into().unwrap());
    let mut entries = Vec::new();
    for _ in 0..count {
        let mut len = [0u8; 4];
        r.read_exact(&mut len)?;
        let mut path = Vec::new();
        (&mut r).take(u32::from_le_bytes(len) as u64).read_to_end(&mut path)?;
        if path.len() != u32::from_le_bytes(len) as usize {
            return Err(bad());
        }
        let mut tail = [0u8; 9];
        r.read_exact(&mut tail)?;
        let flags = tail[8];
        entries.push(Entry {
            path: String::from_utf8(path).map_err(|_| bad())?,
            size: u64::from_le_bytes(tail[..8].try_into().unwrap()),
            dir: flags & 1 != 0,
            whiteout: flags & 2 != 0,
            opaque: flags & 4 != 0,
        });
    }
    if r.read(&mut [0u8; 1])? != 0 {
        return Err(bad());
    }
    Ok(LayerIndex { entries })
}

/// The index of layer `digest`: from `layer-index/<hex>.idx` under the store
/// if present and valid, else built from the blob and written back. A
/// corrupt, truncated or other-version cache is rebuilt silently.
pub fn load_or_build(store: &Store, digest: &str) -> io::Result<LayerIndex> {
    let cache = store.root().join("layer-index").join(format!("{}.idx", digest_hex(digest)?));
    if let Ok(index) = fs::read(&cache).and_then(|b| decode(&b)) {
        return Ok(index);
    }
    let index = build(&store.blob_path(digest)?)?;
    // A cache that cannot be written is only a missed optimisation.
    if let (Some(dir), Ok(bytes)) = (cache.parent(), encode(VERSION, &index)) {
        if fs::create_dir_all(dir).is_ok() {
            let _ = jsonfile::replace(&cache, &bytes, Durable::Later);
        }
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(size: u64, ty: tar::EntryType) -> tar::Header {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(ty);
        h.set_size(size);
        h.set_mode(0o644);
        h.set_cksum();
        h
    }

    fn make_tar(items: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (p, data, dir) in items {
            let ty = if *dir { tar::EntryType::Directory } else { tar::EntryType::Regular };
            let mut h = header(data.len() as u64, ty);
            b.append_data(&mut h, p, *data).unwrap();
        }
        b.into_inner().unwrap()
    }

    fn index_of(items: &[(&str, &[u8], bool)]) -> LayerIndex {
        let dir = scratch("opq");
        let blob = dir.join("l.tar");
        fs::write(&blob, make_tar(items)).unwrap();
        build(&blob).unwrap()
    }

    #[test]
    fn opaque_marker_after_dir_entry_keeps_both() {
        let idx = index_of(&[("d/", b"", true), ("d/.wh..wh..opq", b"", false)]);
        assert_eq!(idx.entries.len(), 1);
        assert!(idx.entries[0].dir && idx.entries[0].opaque);
    }

    #[test]
    fn opaque_marker_before_dir_entry_keeps_both() {
        let idx = index_of(&[("d/.wh..wh..opq", b"", false), ("d/", b"", true)]);
        assert_eq!(idx.entries.len(), 1);
        assert!(idx.entries[0].dir && idx.entries[0].opaque);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("kiri-layerindex-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_blob(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = scratch(name).join("layer");
        fs::write(&p, bytes).unwrap();
        p
    }

    fn paths(i: &LayerIndex) -> Vec<&str> {
        i.entries.iter().map(|e| e.path.as_str()).collect()
    }

    #[test]
    fn build_lists_files_dirs_and_sizes() {
        let t = make_tar(&[("b/f", b"hello", false), ("a", b"", true)]);
        let i = build(&write_blob("lists", &t)).unwrap();
        assert_eq!(paths(&i), ["a", "b/f"]);
        assert!(i.entries[0].dir);
        assert_eq!((i.entries[1].size, i.entries[1].dir), (5, false));
    }

    #[test]
    fn build_normalizes_dot_slash_and_trailing_slash() {
        let t = make_tar(&[("./d/", b"", true), ("./d/x", b"1", false)]);
        let i = build(&write_blob("norm", &t)).unwrap();
        assert_eq!(paths(&i), ["d", "d/x"]);
    }

    #[test]
    fn build_normalizes_repeated_slashes() {
        let t = make_tar(&[(".//x", b"1", false), ("./a//b", b"1", false), ("././/y", b"1", false)]);
        let i = build(&write_blob("slashes", &t)).unwrap();
        assert_eq!(paths(&i), ["a/b", "x", "y"]);
    }

    #[test]
    fn load_or_build_survives_unwritable_cache_dir() {
        let (store, digest, _) = store_with_layer("nocache");
        fs::write(store.root().join("layer-index"), b"not a dir").unwrap();
        let i = load_or_build(&store, &digest).unwrap();
        assert_eq!(paths(&i), ["f"]);
    }

    #[test]
    fn build_marks_whiteout_target_and_opaque_dir() {
        let t = make_tar(&[("d/.wh.gone", b"", false), ("e/.wh..wh..opq", b"", false), (".wh.top", b"", false)]);
        let i = build(&write_blob("wh", &t)).unwrap();
        assert_eq!(paths(&i), ["d/gone", "e", "top"]);
        assert!(i.entries[0].whiteout && !i.entries[0].opaque);
        assert!(i.entries[1].opaque && !i.entries[1].whiteout);
        assert!(i.entries[2].whiteout);
    }

    #[test]
    fn build_keeps_last_of_duplicate_paths() {
        let t = make_tar(&[("f", b"1", false), ("f", b"22", false)]);
        let i = build(&write_blob("dup", &t)).unwrap();
        assert_eq!(i.entries.len(), 1);
        assert_eq!(i.entries[0].size, 2);
    }

    #[test]
    fn build_reads_gzip_and_zstd() {
        let t = make_tar(&[("f", b"abc", false)]);
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(&t).unwrap();
        let i = build(&write_blob("gz", &gz.finish().unwrap())).unwrap();
        assert_eq!(paths(&i), ["f"]);
        let z = ruzstd::encoding::compress_to_vec(&t[..], ruzstd::encoding::CompressionLevel::Fastest);
        let i = build(&write_blob("zst", &z)).unwrap();
        assert_eq!((paths(&i), i.entries[0].size), (vec!["f"], 3));
    }

    fn store_with_layer(name: &str) -> (Store, String, std::path::PathBuf) {
        let root = scratch(name);
        let store = Store::open(&root).unwrap();
        let hex = "ab".repeat(32);
        let digest = format!("sha256:{hex}");
        let blob = store.blob_path(&digest).unwrap();
        fs::create_dir_all(blob.parent().unwrap()).unwrap();
        fs::write(&blob, make_tar(&[("f", b"abc", false)])).unwrap();
        (store, digest, blob)
    }

    fn cache_of(store: &Store, digest: &str) -> std::path::PathBuf {
        store.root().join("layer-index").join(format!("{}.idx", digest_hex(digest).unwrap()))
    }

    #[test]
    fn load_or_build_writes_cache_then_hits() {
        let (store, digest, blob) = store_with_layer("cache");
        let a = load_or_build(&store, &digest).unwrap();
        assert!(cache_of(&store, &digest).exists());
        fs::remove_file(blob).unwrap();
        assert_eq!(load_or_build(&store, &digest).unwrap(), a);
    }

    #[test]
    fn load_or_build_rebuilds_on_truncated_cache() {
        let (store, digest, _) = store_with_layer("trunc");
        let a = load_or_build(&store, &digest).unwrap();
        let c = cache_of(&store, &digest);
        let bytes = fs::read(&c).unwrap();
        fs::write(&c, &bytes[..bytes.len() / 2]).unwrap();
        assert_eq!(load_or_build(&store, &digest).unwrap(), a);
        assert!(decode(&fs::read(&c).unwrap()).is_ok());
    }

    #[test]
    fn load_or_build_rebuilds_on_wrong_version() {
        let (store, digest, _) = store_with_layer("ver");
        let a = load_or_build(&store, &digest).unwrap();
        let c = cache_of(&store, &digest);
        fs::write(&c, encode(VERSION + 1, &LayerIndex::default()).unwrap()).unwrap();
        assert_eq!(load_or_build(&store, &digest).unwrap(), a);
        assert!(decode(&fs::read(&c).unwrap()).is_ok());
    }
}
