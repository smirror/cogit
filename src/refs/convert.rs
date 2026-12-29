//! Translate physical records, not just visible tips. The caller holds maintenance
//! guards on the validated source and a disposable, freshly initialized target.
use super::*;
use crate::convert::ref_name;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn copy(
    source: &Repository,
    target: &Repository,
    ids: &BTreeMap<ObjectId, ObjectId>,
    paths: &BTreeSet<String>,
) -> io::Result<()> {
    let tables = source.reftable()?;
    if tables != target.reftable()?
        || source.hash_kind() == target.hash_kind()
        || !paths.contains("HEAD")
        || tables != paths.contains("reftable")
    {
        return Err(invalid("inconsistent reference conversion layout"));
    }
    let map = Mapping {
        source,
        target,
        ids,
    };
    if tables {
        if paths.iter().any(|p| {
            p == "packed-refs"
                || p == "logs"
                || p.starts_with("logs/")
                || (p.starts_with("refs/") && p != "refs/heads")
        }) {
            return Err(invalid("mixed files and reftable references"));
        }
        return reftable::convert::copy(&map);
    }
    if paths.contains("packed-refs") {
        map.packed()?;
    }
    for path in paths {
        if path != "HEAD" && !path.starts_with("refs/") && !path.starts_with("logs/") {
            continue;
        }
        if fs::symlink_metadata(source.git_dir().join(path))?.is_dir() {
            continue;
        }
        if let Some(name) = path.strip_prefix("logs/") {
            validate(name)?;
            map.log(name)?;
        } else {
            let value = read_loose(source, path)?;
            let value = match value.strip_prefix("ref: ") {
                Some(name) => format!("ref: {}", map.name(name)?),
                None => map.id(source.hash_kind().parse(&value)?)?.to_string(),
            };
            let name = map.name(path)?;
            if name != "HEAD" && target.git_dir().join(&name).try_exists()? {
                return Err(invalid(
                    "converted ref collides on the destination filesystem",
                ));
            }
            RefLock::acquire(target, &name)?.publish(value)?;
        }
    }
    // Validate the combined namespace after renaming (including packed shadows).
    target.ref_names("refs")?;
    target.resolve_ref("HEAD")?;
    Ok(())
}

pub(super) struct Mapping<'a> {
    pub(super) source: &'a Repository,
    pub(super) target: &'a Repository,
    ids: &'a BTreeMap<ObjectId, ObjectId>,
}

impl Mapping<'_> {
    pub(super) fn name(&self, name: &str) -> io::Result<String> {
        let mapped = ref_name(name, self.ids)?;
        validate(&mapped)?;
        Ok(mapped)
    }

    pub(super) fn id(&self, id: ObjectId) -> io::Result<ObjectId> {
        self.source.hash_kind().check(id)?;
        let mapped = *self
            .ids
            .get(&id)
            .ok_or_else(|| invalid("unmapped reference ID"))?;
        if id.is_zero() || mapped.is_zero() {
            return Err(invalid("null reference ID"));
        }
        self.target.hash_kind().check(mapped)
    }

    pub(super) fn log_id(&self, id: ObjectId) -> io::Result<ObjectId> {
        if id == self.source.hash_kind().zero() {
            return Ok(self.target.hash_kind().zero());
        }
        self.id(id)
    }

    pub(super) fn peeled(&self, tip: ObjectId, peeled: ObjectId) -> io::Result<ObjectId> {
        if tip == peeled || self.source.peel(tip, self.source.objects().read(&tip)?)?.0 != peeled {
            return Err(invalid("inconsistent peeled reference"));
        }
        self.id(peeled)
    }

    fn text(&self, path: &str) -> io::Result<String> {
        // Same bound as the packed-refs and files reflog parsers. Never
        // convert a valid-looking prefix of an oversized file.
        const LIMIT: u64 = 16 * 1024 * 1024;
        let mut data = String::new();
        regular(self.source, path)?
            .take(LIMIT + 1)
            .read_to_string(&mut data)?;
        if data.len() as u64 > LIMIT {
            return Err(invalid("oversized reference metadata"));
        }
        Ok(data)
    }

    fn packed(&self) -> io::Result<()> {
        // Check traits, ordering and names before translating. Backup names may
        // sort differently, so keep each peel with its tip while reordering.
        Packed::read(self.source)?;
        let data = self.text("packed-refs")?;
        let mut lines = data.lines().peekable();
        let mut lock = RefLock::acquire_path(self.target, "packed-refs")?;
        let mut out = io::BufWriter::new(&lock.file);
        if let Some(header) = lines.next_if(|l| l.starts_with('#')) {
            writeln!(out, "{header}")?;
        }
        let mut entries = BTreeMap::new();
        let hash = self.source.hash_kind();
        while let Some(line) = lines.next() {
            let (raw, name) = line.split_once(' ').ok_or_else(changed)?;
            let tip = hash.parse(raw)?;
            let peeled = lines
                .next_if(|l| l.starts_with('^'))
                .map(|l| self.peeled(tip, hash.parse(&l[1..])?))
                .transpose()?;
            if entries
                .insert(self.name(name)?, (self.id(tip)?, peeled))
                .is_some()
            {
                return Err(invalid("duplicate converted packed reference"));
            }
        }
        for (name, (id, peeled)) in entries {
            writeln!(out, "{id} {name}")?;
            if let Some(id) = peeled {
                writeln!(out, "^{id}")?;
            }
        }
        out.flush()?;
        drop(out);
        lock.commit()
    }

    fn log(&self, name: &str) -> io::Result<()> {
        let data = self.text(&format!("logs/{name}"))?;
        let name = self.name(name)?;
        let path = format!("logs/{name}");
        if self.target.git_dir().join(&path).try_exists()? {
            return Err(invalid(
                "converted log collides on the destination filesystem",
            ));
        }
        let mut lock = RefLock::acquire_path(self.target, &path)?;
        let mut out = io::BufWriter::new(&lock.file);
        let hash = self.source.hash_kind();
        for line in data.split_inclusive('\n') {
            let (old, rest) = line.split_once(' ').ok_or_else(changed)?;
            let (new, suffix) = rest.split_once(' ').ok_or_else(changed)?;
            let old = self.log_id(hash.parse(old)?)?;
            let new = self.log_id(hash.parse(new)?)?;
            write!(out, "{old} {new} {suffix}")?;
        }
        out.flush()?;
        drop(out);
        lock.commit()?;
        // Apply the normal parser and size limit to the new width as well.
        self.target.reflog_ids(&name)?;
        Ok(())
    }
}
