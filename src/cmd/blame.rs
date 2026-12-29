//! Pass final line numbers backwards through unchanged gaps in parent diffs.
use cogit::delta_diff::{bounded_myers, is_text, lines, rename_source};
use cogit::graph::topological_order;
use cogit::index::{validate_path, Snapshot, Tracked};
use cogit::object::blob::Blob;
use cogit::object::store::ObjectStore;
use cogit::object::tree::{quote_name, Mode};
use cogit::object::{Object, ObjectId};
use cogit::repository::Repository;
use cogit::snapshot::MAX_DEPTH;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::rc::Rc;

#[derive(clap::Args)]
#[command(
    allow_missing_positional = true,
    override_usage = "cogit blame [--line-porcelain] [REV] [--] <PATH>",
    after_help = "Default columns (tab-separated): commit ID, quoted original path, original line, final line, saved content. Line numbers start at 1."
)]
pub struct Blame {
    /// Commit ID, branch or tag.
    #[arg(default_value = "HEAD")]
    rev: String,
    /// Repository-relative file path, not a working-tree lookup.
    path: PathBuf,
    /// Print a Git line-porcelain subset: header, filename and content per line.
    #[arg(long)]
    line_porcelain: bool,
}

const MAX_LINES: usize = 200_000;
const MAX_OUTPUT: usize = 32 << 20;

fn charge(remaining: &mut usize, cost: usize) -> io::Result<()> {
    *remaining = remaining
        .checked_sub(cost)
        .ok_or_else(|| io::Error::other("blame resource limit exceeded"))?;
    Ok(())
}

struct Node {
    tree: ObjectId,
    parents: Vec<ObjectId>,
}

// Keep links, not commit messages. Topological order lets lines arriving via
// unequal merge lanes share a single comparison at their common ancestor.
fn history(
    store: &ObjectStore,
    start: ObjectId,
    first: Object,
) -> io::Result<HashMap<ObjectId, Node>> {
    let mut nodes = HashMap::new();
    let mut edges = 100_000;
    let mut metadata = 128 << 20;
    let mut pending = Vec::new();
    let mut current = (start, first);
    loop {
        let (id, object) = current;
        let Object::Commit(commit) = object else {
            return Err(io::Error::other(format!("blame expected a commit at {id}")));
        };
        charge(&mut edges, commit.parents().len())?;
        charge(
            &mut metadata,
            commit.message().len()
                + commit.author().as_str().len()
                + commit.committer().as_str().len(),
        )?;
        pending.extend_from_slice(commit.parents());
        nodes.insert(
            id,
            Node {
                tree: commit.tree(),
                parents: commit.parents().to_vec(),
            },
        );
        while pending.last().is_some_and(|id| nodes.contains_key(id)) {
            pending.pop();
        }
        let Some(id) = pending.pop() else { break };
        current = (id, store.read(&id)?);
    }
    Ok(nodes)
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct File {
    path: Rc<[u8]>,
    blob: ObjectId,
}

struct Trace {
    store: ObjectStore,
    tree_bytes: usize,
    blob_bytes: usize,
    rename_bytes: usize,
    diff_steps: usize,
}

impl Trace {
    // Follow only the requested path on ordinary edges. A missing name needs
    // both sets of names for the rename detector, not all their blob contents.
    fn files(&mut self, root: ObjectId, only: Option<&[u8]>) -> io::Result<Snapshot> {
        let mut files = Snapshot::new();
        let mut pending = vec![(root, Vec::new(), 0)];
        while let Some((id, prefix, depth)) = pending.pop() {
            if depth >= MAX_DEPTH {
                return Err(io::Error::other("tree nesting limit exceeded"));
            }
            let Object::Tree(tree) = self.store.read(&id)? else {
                return Err(io::Error::other("expected tree in blame history"));
            };
            let component = only.and_then(|key| key[prefix.len()..].split(|&b| b == b'/').next());
            for entry in tree.entries() {
                charge(&mut self.tree_bytes, 64 + entry.name.len())?;
                if component.is_some_and(|name| name != entry.name) {
                    continue;
                }
                charge(&mut self.tree_bytes, prefix.len())?;
                let mut path = prefix.clone();
                path.extend_from_slice(&entry.name);
                if entry.mode == Mode::Directory {
                    if only.is_none_or(|key| key.len() > path.len()) {
                        path.push(b'/');
                        pending.push((entry.id, path, depth + 1));
                    }
                } else {
                    files.insert(
                        path,
                        Tracked {
                            id: entry.id,
                            mode: entry.mode,
                            intent: false,
                        },
                    );
                }
            }
        }
        Ok(files)
    }

    fn file(&mut self, tree: ObjectId, path: &[u8]) -> io::Result<Option<ObjectId>> {
        Ok(self.files(tree, Some(path))?.get(path).map(|file| file.id))
    }

    fn parent_file(
        &mut self,
        before: ObjectId,
        after: ObjectId,
        file: &File,
    ) -> io::Result<Option<File>> {
        if before == after {
            charge(&mut self.tree_bytes, file.path.len())?;
            return Ok(Some(file.clone()));
        }
        if let Some(blob) = self.file(before, &file.path)? {
            return Ok(Some(File {
                path: file.path.clone(),
                blob,
            }));
        }
        let old = self.files(before, None)?;
        let new = self.files(after, None)?;
        // Bound retained destination histograms, including many short lines.
        let mut signatures = 32 << 20;
        let from = rename_source(&old, &new, &file.path, &mut self.rename_bytes, |_, f| {
            let blob = self.store.read_blob(&f.id)?;
            charge(&mut self.blob_bytes, blob.size())?;
            let count = blob.content().split_inclusive(|&b| b == b'\n').count();
            charge(
                &mut signatures,
                blob.size().saturating_add(count.saturating_mul(96)),
            )?;
            Ok(blob)
        })?;
        Ok(from.map(|name| File {
            path: Rc::from(name),
            blob: old[name].id,
        }))
    }

    fn text(&mut self, id: ObjectId) -> io::Result<Blob> {
        let blob = self.store.read_blob(&id)?;
        charge(&mut self.blob_bytes, blob.size())?;
        if !is_text(blob.content()) {
            return Err(io::Error::other(format!("cannot blame binary blob {id}")));
        }
        if blob
            .content()
            .split_inclusive(|&b| b == b'\n')
            .take(MAX_LINES + 1)
            .count()
            > MAX_LINES
        {
            return Err(io::Error::other("blame line limit exceeded"));
        }
        Ok(blob)
    }
}

#[derive(Clone, Copy)]
struct Line {
    current: usize,
    final_index: usize,
}

// Intern full lines (including terminators) so each Myers comparison has
// constant cost even with many almost-identical long lines.
fn transfer(
    old: &[u8],
    new: &[u8],
    remaining: &mut Vec<Line>,
    steps: &mut usize,
) -> io::Result<Vec<Line>> {
    let mut keys = HashMap::new();
    let [old, new] = [old, new].map(|data| {
        data.split_inclusive(|&b| b == b'\n')
            .map(|line| {
                let next = keys.len();
                *keys.entry(line).or_insert(next)
            })
            .collect::<Vec<_>>()
    });
    let edits = bounded_myers(&old, &new, steps)
        .ok_or_else(|| io::Error::other("blame diff limit exceeded"))?;
    let mut mapping = vec![None; new.len()];
    let (mut x, mut y) = (0, 0);
    for edit in edits {
        for (slot, index) in mapping[y..edit.new.start].iter_mut().zip(x..edit.old.start) {
            *slot = Some(index);
        }
        (x, y) = (edit.old.end, edit.new.end);
    }
    for (slot, index) in mapping[y..].iter_mut().zip(x..) {
        *slot = Some(index);
    }
    let mut passed = Vec::new();
    remaining.retain(|line| {
        if let Some(current) = mapping[line.current] {
            passed.push(Line { current, ..*line });
            false
        } else {
            true
        }
    });
    Ok(passed)
}

struct Origin {
    commit: ObjectId,
    path: Rc<[u8]>,
    number: usize,
}

fn render(content: &[&[u8]], origins: Vec<Option<Origin>>, porcelain: bool) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    for (i, (line, origin)) in content.iter().zip(origins).enumerate() {
        let Origin {
            commit,
            path,
            number,
        } = origin.ok_or_else(|| io::Error::other("unattributed line"))?;
        let final_number = i + 1;
        if porcelain {
            write!(out, "{commit} {number} {final_number} 1\nfilename ")?;
            quote_name(&mut out, &path)?;
            out.extend_from_slice(b"\n\t");
        } else {
            write!(out, "{commit}\t")?;
            quote_name(&mut out, &path)?;
            write!(out, "\t{number}\t{final_number}\t")?;
        }
        let newline = porcelain && !line.ends_with(b"\n");
        if out.len() + line.len() + usize::from(newline) > MAX_OUTPUT {
            return Err(io::Error::other("blame output limit exceeded"));
        }
        out.extend_from_slice(line);
        if newline {
            out.push(b'\n');
        }
    }
    Ok(out)
}

pub fn run(args: Blame) -> io::Result<Vec<u8>> {
    let path = args.path.as_os_str().as_encoded_bytes();
    validate_path(path)?;
    let repo = Repository::discover(".")?;
    let (start, object) = repo.peeled_revision(&args.rev)?;
    let mut trace = Trace {
        store: repo.objects(),
        tree_bytes: 64 << 20,
        blob_bytes: 256 << 20,
        rename_bytes: 128 << 20,
        diff_steps: 16_000_000,
    };
    let nodes = history(&trace.store, start, object)?;
    let blob = trace
        .file(nodes[&start].tree, path)?
        .ok_or_else(|| io::Error::other("no such file at requested revision"))?;
    let saved = trace.text(blob)?;
    if saved.size() > MAX_OUTPUT {
        return Err(io::Error::other("blame output limit exceeded"));
    }
    let content = lines(saved.content());
    let mut origins: Vec<Option<Origin>> = (0..content.len()).map(|_| None).collect();
    let initial: Vec<_> = (0..content.len())
        .map(|i| Line {
            current: i,
            final_index: i,
        })
        .collect();
    let file = File {
        path: Rc::from(path),
        blob,
    };
    let mut pending = HashMap::from([(start, HashMap::from([(file, initial)]))]);
    for id in topological_order(nodes.iter().map(|(&id, n)| (id, n.parents.as_slice())))? {
        let Some(files) = pending.remove(&id) else {
            continue;
        };
        let node = &nodes[&id];
        for (file, mut remaining) in files {
            if remaining.is_empty() {
                continue;
            }
            let mut pass = |parent, source, mut lines: Vec<Line>| {
                if !lines.is_empty() {
                    pending
                        .entry(parent)
                        .or_default()
                        .entry(source)
                        .and_modify(|earlier| earlier.append(&mut lines))
                        .or_insert(lines);
                }
            };
            let mut parents = Vec::new();
            for &parent in &node.parents {
                if let Some(source) = trace.parent_file(nodes[&parent].tree, node.tree, &file)? {
                    parents.push((parent, source));
                }
            }
            // Like Git, prefer a whole-file match even on a later parent.
            // Otherwise the first parent matching each line takes it.
            if let Some((parent, source)) = parents.iter().find(|(_, old)| old.blob == file.blob) {
                pass(*parent, source.clone(), remaining);
                continue;
            }
            if !parents.is_empty() {
                let child = trace.text(file.blob)?;
                for (parent, source) in parents {
                    if remaining.is_empty() {
                        break;
                    }
                    let old = trace.text(source.blob)?;
                    let passed = transfer(
                        old.content(),
                        child.content(),
                        &mut remaining,
                        &mut trace.diff_steps,
                    )?;
                    pass(parent, source, passed);
                }
            }
            for line in remaining {
                origins[line.final_index] = Some(Origin {
                    commit: id,
                    path: file.path.clone(),
                    number: line.current + 1,
                });
            }
        }
    }
    render(&content, origins, args.line_porcelain)
}
