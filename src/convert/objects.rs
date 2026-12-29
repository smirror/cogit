use crate::graph::topological_order;
use crate::index::invalid;
use crate::object::commit::Commit;
use crate::object::tag::Tag;
use crate::object::tree::Tree;
use crate::object::{Object, ObjectId};
use crate::repository::Repository;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;

pub(super) fn copy(
    source: &Repository,
    target: &Repository,
    ids: &BTreeSet<ObjectId>,
) -> io::Result<BTreeMap<ObjectId, ObjectId>> {
    if source.hash_kind() == target.hash_kind() {
        return Err(invalid("conversion requires a different object format"));
    }
    let input = source.objects();
    let output = target.objects();
    let mut translated = BTreeMap::new();
    let mut written = HashSet::new();
    let mut kinds = HashMap::new();
    let mut graph = Vec::new();

    // Copy leaves immediately. Keep only non-blob dependencies, not payloads
    // or a history-sized stack of decoded objects, during the iterative sort.
    for &id in ids {
        source.hash_kind().check(id)?;
        let object = input.read(&id)?;
        kinds.insert(id, object.kind());
        let links = match &object {
            Object::Blob(blob) => {
                let new = output.write_blob(blob)?;
                if !written.insert(new) {
                    return Err(invalid("converted object ID collision"));
                }
                translated.insert(id, new);
                continue;
            }
            Object::Tree(tree) => tree
                .entries()
                .iter()
                .filter(|entry| entry.mode.kind() == "tree")
                .map(|entry| entry.id)
                .collect(),
            Object::Commit(commit) => {
                let mut links = commit.parents().to_vec();
                links.push(commit.tree());
                links
            }
            Object::Tag(tag) if tag.target_kind() == "blob" => Vec::new(),
            Object::Tag(tag) => vec![tag.target()],
        };
        if source.hash_kind().digest(&object.as_bytes()) != id {
            return Err(invalid(format!("non-canonical object {id}")));
        }
        graph.push((id, links));
    }
    // The graph routine emits dependents first. Reverse that order so each
    // actual ID field can be resolved without changing its position.
    let order = topological_order(graph.iter().map(|(id, links)| (*id, links.as_slice())))?;
    drop(graph);
    for id in order.into_iter().rev() {
        let lookup = |old: ObjectId, kind: &str| {
            if kinds.get(&old).copied() != Some(kind) {
                return Err(invalid(format!("expected {kind} at {old}")));
            }
            translated
                .get(&old)
                .copied()
                .ok_or_else(|| invalid(format!("missing dependency {old}")))
        };
        let object = match input.read(&id)? {
            Object::Tree(tree) => {
                let mut entries = tree.entries().to_vec();
                for entry in &mut entries {
                    entry.id = lookup(entry.id, entry.mode.kind())?;
                }
                Object::Tree(Tree::new(entries)?)
            }
            Object::Commit(commit) => {
                let parents = commit
                    .parents()
                    .iter()
                    .map(|&p| lookup(p, "commit"))
                    .collect::<io::Result<_>>()?;
                Object::Commit(Commit::new(
                    lookup(commit.tree(), "tree")?,
                    parents,
                    commit.author().clone(),
                    commit.committer().clone(),
                    commit.message().to_vec(),
                )?)
            }
            Object::Tag(tag) => {
                Object::Tag(retarget(&tag, lookup(tag.target(), tag.target_kind())?)?)
            }
            Object::Blob(_) => return Err(invalid("unexpected blob in dependency graph")),
        };
        let new = output.write(&object)?;
        if !written.insert(new) {
            return Err(invalid("converted object ID collision"));
        }
        translated.insert(id, new);
    }
    Ok(translated)
}

fn retarget(tag: &Tag, target: ObjectId) -> io::Result<Tag> {
    // Commit signatures are unsupported headers in Commit::decode. Git tag
    // signatures instead live in the otherwise opaque message body.
    let bytes = tag.encode();
    if bytes.split(|&b| b == b'\n').any(|line| {
        line.starts_with(b"-----BEGIN PGP SIGNATURE-----")
            || line.starts_with(b"-----BEGIN PGP MESSAGE-----")
            || line.starts_with(b"-----BEGIN SSH SIGNATURE-----")
            || line.starts_with(b"-----BEGIN SIGNED MESSAGE-----")
    }) {
        return Err(invalid("cannot convert a signed tag"));
    }
    let header = format!("object {}\n", tag.target());
    let rest = bytes
        .strip_prefix(header.as_bytes())
        .ok_or_else(|| invalid("invalid tag object header"))?;
    let mut data = format!("object {target}\n").into_bytes();
    data.extend_from_slice(rest);
    Tag::decode(&data)
}
