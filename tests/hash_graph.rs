mod common;

use cogit::graph::{self, CommitGraph};
use cogit::object::blob::Blob;
use cogit::object::commit::{Commit, Signature};
use cogit::object::tree::{Entry, Mode, Tree};
use cogit::object::{HashKind, Object, ObjectId};
use cogit::repository::Repository;
use common::{success, Sandbox};
use std::fs;

fn save(repo: &Repository, tree: ObjectId, parents: &[ObjectId], seconds: u64) -> ObjectId {
    let sig = Signature::new("Test", "a@example.com", &format!("{seconds} +0000")).unwrap();
    let commit = Commit::new(tree, parents.to_vec(), sig.clone(), sig, b"test\n".to_vec()).unwrap();
    let id = repo.objects().write(&Object::Commit(commit)).unwrap();
    repo.update_ref("HEAD", id, repo.resolve_ref("HEAD").unwrap().id)
        .unwrap();
    id
}

fn fixture(hash: HashKind) -> (Sandbox, Repository, ObjectId, ObjectId) {
    let s = Sandbox::new();
    let (repo, _) = Repository::init_with_formats(&s.work, None, Some(hash)).unwrap();
    let tree = Tree::new(vec![Entry {
        mode: Mode::File,
        name: b"file".to_vec(),
        id: repo
            .objects()
            .write_blob(&Blob::new(b"hello".to_vec()))
            .unwrap(),
    }])
    .unwrap();
    let tree = repo.objects().write(&Object::Tree(tree)).unwrap();
    let root = save(&repo, tree, &[], 4_000_000_000);
    (s, repo, tree, root)
}

fn chunk<'a>(bytes: &'a [u8], name: &[u8]) -> &'a [u8] {
    let table = bytes[8..8 + 12 * (usize::from(bytes[6]) + 1)]
        .as_chunks::<12>()
        .0;
    let [start, end] = table
        .array_windows::<2>()
        .find(|[entry, _]| &entry[..4] == name)
        .unwrap();
    let offset = |entry: &[u8; 12]| u64::from_be_bytes(entry[4..].try_into().unwrap()) as usize;
    &bytes[offset(start)..offset(end)]
}

#[test]
fn sha256_single_conversion_and_split_layers_interoperate_with_git() {
    let (s, repo, tree, root) = fixture(HashKind::Sha256);
    let info = repo.git_dir().join("objects/info");
    let single = info.join("commit-graph");
    let dir = info.join("commit-graphs");
    let manifest = dir.join("commit-graph-chain");
    let layer = |id: &str| dir.join(format!("graph-{id}.graph"));
    let receipt = repo.git_dir().join("commit-graph.checksum");
    success(s.cogit().args(["commit-graph", "write", "--changed-paths"]));
    success(s.git().args(["commit-graph", "verify"]));
    let bytes = fs::read(&single).unwrap();
    assert_eq!(&bytes[..6], b"CGPH\x01\x02");
    assert_eq!(chunk(&bytes, b"OIDL"), root.as_bytes());
    let record = chunk(&bytes, b"CDAT");
    assert_eq!(record.len(), 48);
    assert_eq!(&record[..32], tree.as_bytes());
    let digest = &bytes[bytes.len() - 32..];
    assert_eq!(fs::read(&receipt).unwrap(), digest);
    CommitGraph::write_split(&repo, true, false).unwrap();
    assert!(!single.exists());
    assert_eq!(fs::read(layer(&hex::encode(digest))).unwrap(), bytes);

    // Start a generation-v2 chain, then alternate writers across clock skew.
    CommitGraph::write_split(&repo, true, true).unwrap();
    let a = save(&repo, tree, &[root], 946_782_245);
    success(s.git().args([
        "commit-graph",
        "write",
        "--reachable",
        "--changed-paths",
        "--split=no-merge",
    ]));
    assert_eq!(CommitGraph::verify_split(&repo).unwrap(), 2);
    let empty = repo
        .objects()
        .write(&Object::Tree(Tree::new(vec![]).unwrap()))
        .unwrap();
    let side = save(&repo, empty, &[root], 946_782_246);
    let tip = save(&repo, empty, &[a, root, side], 946_782_247);
    assert_eq!(CommitGraph::write_split(&repo, true, false).unwrap(), 4);
    success(s.git().args(["commit-graph", "verify"]));
    let chain = fs::read_to_string(&manifest).unwrap();
    let ids: Vec<_> = chain.lines().collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.iter().all(|id| id.len() == 64));
    let upper = fs::read(layer(ids[2])).unwrap();
    assert_eq!(
        chunk(&upper, b"BASE"),
        hex::decode(ids[..2].concat()).unwrap()
    );
    assert_eq!(chunk(&upper, b"EDGE").len(), 8);
    assert_eq!(chunk(&upper, b"GDO2").len(), 16);
    assert_eq!(hex::encode(fs::read(&receipt).unwrap()), ids[2]);
    let graph = CommitGraph::read(&repo).unwrap();
    assert_eq!(graph.generation(tip), Some(3));
    assert!(!graph.might_change(a, b"file"));
    assert!(graph.might_change(tip, b"file"));
    assert!(graph.ancestry(&repo, side, tip).unwrap().found);
    assert_eq!(CommitGraph::verify_split(&repo).unwrap(), 4);
}

#[test]
fn mixed_hashes_never_select_the_graph_format_or_authorize_a_receipt() {
    use HashKind::{Sha1, Sha256};
    for (hash, other) in [(Sha1, Sha256), (Sha256, Sha1)] {
        let (_s, repo, tree, root) = fixture(hash);
        let foreign = other.digest(b"foreign");
        assert!(
            graph::topological_order([(root, &[][..]), (foreign, &[][..])].into_iter()).is_err()
        );
        assert!(graph::is_ancestor(&repo, foreign, root).is_err());
        let info = repo.git_dir().join("objects/info");
        let single = info.join("commit-graph");
        let receipt = repo.git_dir().join("commit-graph.checksum");
        CommitGraph::write(&repo, true).unwrap();
        let original = fs::read(&single).unwrap();
        let end = original.len() - hash.len();
        let mut wrong = original[..end].to_vec();
        wrong[5] = other.version();
        let id = hash.digest(&wrong);
        wrong.extend_from_slice(id.as_bytes());
        fs::write(&single, &wrong).unwrap();
        fs::write(&receipt, id.as_bytes()).unwrap();
        assert!(CommitGraph::read(&repo).is_err());
        assert!(CommitGraph::write(&repo, true).is_err());
        assert!(CommitGraph::write_split(&repo, true, true).is_err());
        assert_eq!(fs::read(&single).unwrap(), wrong);

        // A wrong-width receipt sharing the digest prefix must not skip object validation.
        let mut forged = original[..end].to_vec();
        let start = forged
            .windows(hash.len())
            .position(|w| w == tree.as_bytes())
            .unwrap();
        forged[start] ^= 1;
        let id = hash.digest(&forged);
        forged.extend_from_slice(id.as_bytes());
        let mut prefix = id.as_bytes().to_vec();
        prefix.resize(other.len(), 0);
        fs::write(&receipt, prefix).unwrap();
        fs::write(&single, forged).unwrap();
        assert!(CommitGraph::read(&repo).is_err());
        fs::write(&single, original).unwrap();
        assert!(CommitGraph::read(&repo).is_ok());
        fs::remove_file(&receipt).unwrap();
        CommitGraph::write_split(&repo, true, false).unwrap();
        let manifest = info.join("commit-graphs/commit-graph-chain");
        let chain = fs::read_to_string(&manifest).unwrap();
        let mixed = format!("{chain}{foreign}\n");
        fs::write(&manifest, &mixed).unwrap();
        // Reject the manifest itself, before looking for a nonexistent foreign layer.
        assert_eq!(
            CommitGraph::verify_split(&repo).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert!(CommitGraph::write_split(&repo, true, false).is_err());
        assert_eq!(fs::read_to_string(&manifest).unwrap(), mixed);
    }
}
