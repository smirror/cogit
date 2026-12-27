mod common;

use cogit::object::blob::Blob;
use cogit::object::id::{ObjectId, ParseObjectIdError};
use cogit::object::store::{ObjectStore, MAX_BLOB_SIZE};
use common::{failure, success, success_with_input, Sandbox};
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

fn write_encoded(root: &std::path::Path, id: &ObjectId, raw: &[u8]) {
    let path = object_path(root, id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut encoder = ZlibEncoder::new(fs::File::create(path).unwrap(), Compression::default());
    encoder.write_all(raw).unwrap();
    encoder.finish().unwrap();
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
    let mut missing = s.git();
    missing.args([
        "cat-file",
        "blob",
        "0000000000000000000000000000000000000000",
    ]);
    failure(&mut missing);
    let contents = [
        Vec::new(),
        b"hello\n".to_vec(),
        b"no trailing newline".to_vec(),
        vec![0, 0xff, b'a', 0, 0x80, b'\n'],
    ];

    for content in contents {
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

        let mut native_write = s.git();
        native_write.args(["hash-object", "-w", "--no-filters", "--stdin"]);
        assert_eq!(
            String::from_utf8(success_with_input(&mut native_write, &content))
                .unwrap()
                .trim()
                .parse::<ObjectId>()
                .unwrap(),
            native_id
        );
        assert_eq!(store.read_blob(&native_id).unwrap().content(), content);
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
