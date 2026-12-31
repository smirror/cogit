//! Compiled only into disposable measurement builds by build_probe.py.
use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);
static EVENTS: Mutex<BTreeMap<&str, u64>> = Mutex::new(BTreeMap::new());
static BLOBS: LazyLock<Mutex<HashSet<crate::object::ObjectId>>> = LazyLock::new(Default::default);

fn now() -> u64 {
    START.elapsed().as_nanos() as u64
}
pub fn mark(key: &'static str) {
    EVENTS.lock().unwrap().entry(key).or_insert(now());
}
pub fn add(key: &'static str, n: u64) {
    *EVENTS.lock().unwrap().entry(key).or_default() += n;
}
pub fn read(raw: &[u8], id: crate::object::ObjectId, loose_bytes: Option<u64>) {
    if let Some(bytes) = loose_bytes {
        add("loose_read_bytes", bytes);
    } else {
        // Reconstructed object bytes, not compressed pack or index I/O.
        add("packed_object_reads", 1);
        add("packed_raw_bytes", raw.len() as u64);
    }
    if raw.starts_with(b"blob ") {
        add("blob_reads", 1);
        add("blob_inflated_bytes", raw.len() as u64);
        if !BLOBS.lock().unwrap().insert(id) {
            add("duplicate_blob_reads", 1);
        }
    } else if raw.starts_with(b"tree ") {
        add("tree_reads", 1);
    }
}
pub fn written(raw: &[u8], bytes: u64) {
    add("loose_write_bytes", bytes);
    add(
        if raw.starts_with(b"tree ") {
            "new_trees"
        } else if raw.starts_with(b"blob ") {
            "new_blobs"
        } else {
            "new_commits"
        },
        1,
    );
}
pub struct Guard(pub std::fs::File, pub u64);
impl std::ops::Deref for Guard {
    type Target = std::fs::File;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
pub fn request() -> u64 {
    mark("lock_request");
    add("attempts", 1);
    now()
}
pub fn acquired(request: u64) -> u64 {
    let at = now();
    add("acquire_ns", at - request);
    add("acquired", 1);
    mark("lock_start");
    at
}
impl Drop for Guard {
    fn drop(&mut self) {
        released(self.1);
    }
}
pub fn released(start: u64) {
    let at = now();
    add("hold_ns", at - start);
    EVENTS.lock().unwrap().insert("lock_end", at);
}
pub fn refused(request: u64) {
    add("refused_ns", now() - request);
}
// Only the temporary diagnostic build contains rendezvous/fault sites.
pub fn gate(at: &str) {
    if std::env::var("SAVE_COST_GATE").as_deref() == Ok(at) {
        eprintln!("READY {at}");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        assert_eq!(line, "go\n");
    }
}
pub struct Report;
impl Drop for Report {
    fn drop(&mut self) {
        mark("response");
        eprintln!(
            "COGIT_PROBE {}",
            serde_json::to_string(&*EVENTS.lock().unwrap()).unwrap()
        );
    }
}
