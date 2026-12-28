mod common;

use cogit::object::blob::Blob;
use cogit::object::id::{ObjectId, ParseObjectIdError};
use cogit::object::store::{ObjectStore, MAX_BLOB_SIZE};
use common::{success, success_with_input, Sandbox};
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::str::FromStr;
use tempfile::tempdir;

fn object_path(root: &std::path::Path, id: &ObjectId) -> std::path::PathBuf {
    let hex = id.to_string();
    root.join(&hex[..2]).join(&hex[2..])
}

fn encode(raw: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(raw).unwrap();
    encoder.finish().unwrap()
}

fn write_encoded(root: &std::path::Path, id: &ObjectId, raw: &[u8]) {
    write_encoded_with_suffix(root, id, raw, b"");
}

fn write_encoded_with_suffix(root: &std::path::Path, id: &ObjectId, raw: &[u8], suffix: &[u8]) {
    let mut compressed = encode(raw);
    compressed.extend_from_slice(suffix);
    write_compressed(root, id, &compressed);
}

fn write_encoded_missing_tail(
    root: &std::path::Path,
    id: &ObjectId,
    raw: &[u8],
    missing_bytes: usize,
) {
    let mut compressed = encode(raw);
    assert!(missing_bytes <= compressed.len());
    compressed.truncate(compressed.len() - missing_bytes);
    write_compressed(root, id, &compressed);
}

fn write_compressed(root: &std::path::Path, id: &ObjectId, compressed: &[u8]) {
    let path = object_path(root, id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, compressed).unwrap();
}

#[test]
fn object_id_round_trips_raw_bytes_and_validates_hex() {
    let raw = [0xab; 20];
    let id = ObjectId::from_bytes(raw);
    assert_eq!(id.to_string(), "ab".repeat(20));
    assert_eq!(ObjectId::from_str(&id.to_string()).unwrap(), id);
    assert_eq!(ObjectId::from_str(&"AB".repeat(20)).unwrap(), id);
    assert_eq!(id.as_bytes(), &raw);
    assert_eq!(
        ObjectId::from_str("not-an-object-id").unwrap_err(),
        ParseObjectIdError::InvalidLength
    );
    assert_eq!(
        ObjectId::from_str(&"z".repeat(40)).unwrap_err(),
        ParseObjectIdError::InvalidHex
    );
}

#[test]
fn blob_ids_match_native_git_for_empty_text_and_arbitrary_binary() {
    let s = Sandbox::new();
    let mut init = s.cogit();
    init.arg("init");
    success(&mut init);
    let store = ObjectStore::new(s.work.join(".cogit/objects"));
    let contents = [
        Vec::new(),
        b"hello\n".to_vec(),
        b"no trailing newline".to_vec(),
        vec![0, 0xff, b'a', 0, 0x80, b'\n'],
    ];

    for (index, content) in contents.into_iter().enumerate() {
        let blob = Blob::new(content.clone());
        let mut native = s.git();
        native.args(["hash-object", "--no-filters", "--stdin"]);
        let native_id = String::from_utf8(success_with_input(&mut native, &content))
            .unwrap()
            .trim()
            .parse::<ObjectId>()
            .unwrap();
        assert_eq!(blob.object_id(), native_id);

        assert_eq!(store.write_blob(&blob).unwrap(), native_id);
        let mut native_read = s.git();
        native_read.args(["cat-file", "blob", &native_id.to_string()]);
        assert_eq!(success(&mut native_read), content);

        // Use a separate, empty object directory so Git itself creates the object.
        let native_root = s.work.join(format!("native-objects-{index}"));
        fs::create_dir(&native_root).unwrap();
        let mut native_write = s.git();
        native_write
            .env("GIT_OBJECT_DIRECTORY", &native_root)
            .args(["hash-object", "-w", "--no-filters", "--stdin"]);
        assert_eq!(
            String::from_utf8(success_with_input(&mut native_write, &content))
                .unwrap()
                .trim()
                .parse::<ObjectId>()
                .unwrap(),
            native_id
        );
        assert_eq!(
            ObjectStore::new(native_root).read_blob(&native_id).unwrap(),
            blob
        );
    }
}

#[test]
fn loose_objects_use_git_fanout_and_zlib_and_repeated_writes_are_safe() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("objects");
    let store = ObjectStore::new(&root);
    let blob = Blob::new(b"loose object bytes".to_vec());
    let id = blob.object_id();

    assert_eq!(store.write_blob(&blob).unwrap(), id);
    assert_eq!(store.write_blob(&blob).unwrap(), id);
    let path = object_path(&root, &id);
    let compressed = fs::read(&path).unwrap();
    let mut decoder = flate2::read::ZlibDecoder::new(compressed.as_slice());
    let mut decoded = Vec::new();
    decoder.read_to_end(&mut decoded).unwrap();
    assert_eq!(decoded, blob.as_bytes());
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn unknown_ids_and_corrupt_loose_objects_are_rejected() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("objects");
    let store = ObjectStore::new(&root);
    let expected = Blob::new(b"expected".to_vec()).object_id();
    assert_eq!(
        store.read_blob(&expected).unwrap_err().kind(),
        ErrorKind::NotFound
    );

    let cases: &[(&str, Option<&[u8]>)] = &[
        ("corrupt zlib", None),
        ("missing separator", Some(b"blob 1")),
        ("unsupported type", Some(b"tree 1\0x")),
        ("non-numeric size", Some(b"blob x\0x")),
        ("declared size mismatch", Some(b"blob 2\0x")),
        ("object ID mismatch", Some(b"blob 9\0different")),
    ];
    for (case, raw) in cases {
        let path = object_path(&root, &expected);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match raw {
            Some(raw) => write_encoded(&root, &expected, raw),
            None => fs::write(&path, b"not a zlib stream").unwrap(),
        }
        assert!(store.read_blob(&expected).is_err(), "accepted {case}");
        fs::remove_file(path).unwrap();
    }

    let oversized_header = format!("blob {}\0", MAX_BLOB_SIZE + 1);
    write_encoded(&root, &expected, oversized_header.as_bytes());
    assert!(
        store.read_blob(&expected).is_err(),
        "accepted oversized blob"
    );
}

#[test]
fn noncanonical_size_header_is_rejected_even_with_the_normalized_object_id() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("objects");
    let store = ObjectStore::new(&root);
    let canonical_id = Blob::new(b"x".to_vec()).object_id();
    write_encoded(&root, &canonical_id, b"blob 01\0x");

    assert_eq!(
        store.read_blob(&canonical_id).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn trailing_bytes_after_a_complete_zlib_stream_are_rejected() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("objects");
    let store = ObjectStore::new(&root);
    let blob = Blob::new(b"valid payload".to_vec());
    write_encoded_with_suffix(
        &root,
        &blob.object_id(),
        &blob.as_bytes(),
        b"trailing garbage",
    );

    assert_eq!(
        store.read_blob(&blob.object_id()).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn zlib_integrity_accepts_matching_streams_and_rejects_truncated_checksums() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("objects");
    let store = ObjectStore::new(&root);
    let blob = Blob::new(b"matching object bytes".to_vec());
    let id = blob.object_id();
    let raw = blob.as_bytes();

    write_encoded(&root, &id, &raw);
    assert_eq!(store.read_blob(&id).unwrap(), blob);

    for missing_checksum_bytes in [1, 2, 4] {
        write_encoded_missing_tail(&root, &id, &raw, missing_checksum_bytes);
        assert!(
            store.read_blob(&id).is_err(),
            "accepted a zlib stream missing {missing_checksum_bytes} checksum bytes"
        );
    }
}

#[test]
fn a_corrupt_existing_object_is_never_replaced() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("objects");
    let store = ObjectStore::new(&root);
    let blob = Blob::new(b"preserve corrupt data".to_vec());
    let id = blob.object_id();
    let path = object_path(&root, &id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"corrupt pre-existing object").unwrap();
    let before = fs::read(&path).unwrap();

    assert!(store.write_blob(&blob).is_err());
    assert_eq!(fs::read(path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn object_store_rejects_symlink_fanout_and_preserves_git_objects() {
    use std::os::unix::fs::symlink;

    let temp = tempdir().unwrap();
    let work = temp.path();
    let git_fanout_root = work.join(".git/objects");
    let cogit_objects = work.join(".cogit/objects");
    let blob = Blob::new(b"do not write through a symlink".to_vec());
    let fanout = blob.object_id().to_string()[..2].to_owned();
    let git_fanout = git_fanout_root.join(&fanout);
    fs::create_dir_all(&git_fanout).unwrap();
    fs::create_dir_all(&cogit_objects).unwrap();
    let sentinel = git_fanout.join("existing-user-data");
    fs::write(&sentinel, b"preserve me").unwrap();
    symlink(&git_fanout, cogit_objects.join(fanout)).unwrap();

    let store = ObjectStore::new(&cogit_objects);
    assert!(store.write_blob(&blob).is_err());
    assert_eq!(
        store.read_blob(&blob.object_id()).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(fs::read(&sentinel).unwrap(), b"preserve me");
    assert_eq!(fs::read_dir(git_fanout).unwrap().count(), 1);
}
