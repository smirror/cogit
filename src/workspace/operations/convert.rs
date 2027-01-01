//! Rewrite immutable operations before publishing their content-addressed cursor.
use super::*;
use crate::convert::ref_name;
use std::collections::BTreeMap;

fn bad() -> io::Error {
    invalid("missing or inconsistent operation history during conversion")
}

fn translate(
    plan: &mut Journal,
    source: HashKind,
    target: HashKind,
    ids: &BTreeMap<ObjectId, ObjectId>,
) -> io::Result<()> {
    let object = |id| target.check(*ids.get(&source.check(id)?).ok_or_else(bad)?);
    for snapshot in [&mut plan.old, &mut plan.new, &mut plan.from, &mut plan.to] {
        for entry in snapshot.values_mut() {
            entry.id = object(entry.id)?;
        }
    }
    for tip in [&mut plan.before, &mut plan.after] {
        let (name, value) = tip.split_once(' ').ok_or_else(bad)?;
        let value = if value.is_empty() {
            String::new()
        } else {
            object(source.parse(value)?)?.to_string()
        };
        *tip = format!("{} {value}", ref_name(name, ids)?);
    }
    let op = plan.op.as_mut().ok_or_else(bad)?;
    for values in [&mut op.before, &mut op.after] {
        for (name, mut value) in std::mem::take(values) {
            if let Some(text) = &mut value {
                *text = match text.strip_prefix("ref: ") {
                    Some(name) => format!("ref: {}", ref_name(name, ids)?),
                    None => object(source.parse(text)?)?.to_string(),
                };
            }
            if values.insert(ref_name(&name, ids)?, value).is_some() {
                return Err(bad());
            }
        }
    }
    op.check_format(target)
}

pub(crate) fn copy(
    source: &Repository,
    target: &Repository,
    ids: &BTreeMap<ObjectId, ObjectId>,
    records: &BTreeSet<String>,
) -> io::Result<()> {
    if !source.git_dir().join("operations").try_exists()? {
        return if records.is_empty() {
            Ok(())
        } else {
            Err(bad())
        };
    }
    let mut cursor = Cursor::load(source)?;
    let mut mapped = BTreeMap::new();
    let mut pending = Vec::new();
    let hash = target.hash_kind();
    // The only valid dependency is unshelve -> shelve. Two passes bound
    // traversal even for cycles, without retaining the embedded indexes.
    let store = |plan: Journal| -> io::Result<String> {
        let bytes = plan.encode(hash)?;
        let new = hash.digest(&bytes).to_string();
        record::publish(target, &format!("operation-{new}"), &bytes, false)?;
        Ok(new)
    };
    for id in records {
        let mut plan = Journal::entry(source, id)?;
        let op = plan.op.as_mut().ok_or_else(bad)?;
        if (op.action == "unshelve") != op.consumes.is_some() {
            return Err(bad());
        }
        if let Some(shelf) = op.consumes.take() {
            // Only regenerate an unshelve if it is exactly the inverse of its shelf.
            op.action = "shelve".into();
            plan.reverse();
            let input = source.hash_kind();
            if input.digest(&plan.encode(input)?).to_string() != shelf {
                return Err(bad());
            }
            pending.push((id, shelf));
        } else {
            translate(&mut plan, source.hash_kind(), hash, ids)?;
            mapped.insert(id.as_str(), store(plan)?);
        }
    }
    for (id, shelf) in pending {
        let new = mapped.get(shelf.as_str()).ok_or_else(bad)?.clone();
        let mut plan = Journal::entry(target, &new)?;
        if plan.operation()?.action != "shelve" {
            return Err(bad());
        }
        plan.reverse();
        let op = plan.op.as_mut().ok_or_else(bad)?;
        op.action = "unshelve".into();
        op.consumes = Some(new);
        mapped.insert(id.as_str(), store(plan)?);
    }
    for id in cursor
        .undo
        .iter_mut()
        .chain(&mut cursor.redo)
        .chain(&mut cursor.shelf)
    {
        *id = mapped.get(id.as_str()).ok_or_else(bad)?.clone();
    }
    cursor.publish(target)
}
