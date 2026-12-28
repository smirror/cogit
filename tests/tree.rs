mod common;

use cogit::object::tree::{Entry, Mode, Tree};
use cogit::object::ObjectId;
use common::{failure, success, success_with_input, Sandbox};

fn entry(name: &[u8], mode: Mode) -> Entry {
    Entry {
        mode,
        name: name.to_vec(),
        id: ObjectId::from_bytes([1; 20]),
    }
}

#[test]
fn tree_rejects_invalid_components_modes_order_and_ids() {
    for name in [
        b"".as_slice(),
        b".",
        b"..",
        b"../x",
        b"a/b",
        b"a\0b",
        b".GiT",
        b".cogit",
    ] {
        assert!(Tree::new(vec![entry(name, Mode::File)]).is_err());
    }
    let file = entry(b"a", Mode::File);
    assert!(Tree::new(vec![
        file.clone(),
        entry(b"a.c", Mode::File),
        entry(b"a", Mode::Directory)
    ])
    .is_err());
    for mode in ["120000", "160000", "040000", "100664", "bogus"] {
        assert!(Tree::decode(&[format!("{mode} x\0").as_bytes(), &[1; 20]].concat()).is_err());
    }
    let encoded = Tree::new(vec![file]).unwrap().encode();
    assert!(Tree::decode(&encoded[..encoded.len() - 1]).is_err());
    assert!(Tree::decode(&[b"100644 x\0".as_slice(), &[0; 20]].concat()).is_err());
    let later = Tree::new(vec![entry(b"b", Mode::File)]).unwrap().encode();
    assert!(Tree::decode(&[later, encoded].concat()).is_err());
}

#[test]
fn independent_git_and_cogit_trees_match_at_every_level() {
    let native = Sandbox::new();
    let ours = Sandbox::new();
    for s in [&ours, &native] {
        success(s.cogit().arg("init"));
    }
    let blob = String::from_utf8(success_with_input(
        native.git().args(["hash-object", "-w", "--stdin"]),
        b"binary\0\xff",
    ))
    .unwrap();
    std::fs::write(ours.work.join("f"), b"binary\0\xff").unwrap();
    assert_eq!(
        success(ours.cogit().args(["hash-object", "-w", "f"])),
        blob.as_bytes()
    );
    let blob = blob.trim();
    failure(ours.cogit().args(["ls-tree", blob]));
    let mut input = Vec::new();
    for depth in 0..18 {
        let id = success_with_input(native.git().args(["mktree", "-z"]), &input);
        assert_eq!(
            success_with_input(ours.cogit().args(["mktree", "-z"]), &input),
            id
        );
        let id = std::str::from_utf8(&id).unwrap().trim();
        for (source, reader) in [(&native, &ours), (&ours, &native)] {
            let listing = success(source.git().args(["ls-tree", id]));
            assert_eq!(success(reader.cogit().args(["ls", id])), listing);
            for args in [
                vec!["ls-tree", "-z", id],
                vec!["cat-file", "-p", id],
                vec!["cat-file", "-s", id],
                vec!["cat-file", "-t", id],
            ] {
                assert_eq!(
                    success(source.git().args(&args)),
                    success(reader.cogit().args(&args))
                );
            }
        }
        input=format!("040000 tree {id}\td\x00100644 blob {blob}\td0\x00100755 blob {blob}\td.c\x00100644 blob {blob}\t{depth}").into_bytes();
        input.extend_from_slice(b"\t\n\xff\0");
    }
}
