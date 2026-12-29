//! GC must understand *all* the data that replay can publish, including
//! operations that have fallen off the redo stack. Stay beside the codec.
use super::*;
use crate::refs::validate;
use std::collections::BTreeMap;

fn bad() -> io::Error {
    invalid("unknown or inconsistent local operation; preserve operation history")
}

impl Repository {
    pub(crate) fn operation_roots(
        &self,
        records: &BTreeSet<&str>,
        has_cursor: bool,
        roots: &mut crate::gc::Roots,
    ) -> io::Result<()> {
        let cursor = Cursor::load(self)?;
        // Serde tolerates unknown fields for ordinary reads. GC cannot: such
        // a field could be a new replay root. Require the writer's exact bytes.
        if has_cursor {
            let mut expected = serde_json::to_vec(&cursor)?;
            expected.extend(self.hash_kind().digest(&expected).as_bytes());
            if expected != read(self, "operations")? {
                return Err(bad());
            }
        } else if !records.is_empty() {
            return Err(bad());
        }
        let mut operations = BTreeMap::new();
        for &id in records {
            let plan = Journal::entry(self, id)?;
            if self
                .hash_kind()
                .digest(&plan.encode(self.hash_kind())?)
                .to_string()
                != id
            {
                return Err(bad());
            }
            for snapshot in [&plan.old, &plan.new, &plan.from, &plan.to] {
                roots.extend(snapshot.values().map(|entry| (entry.id, Some("blob"))));
            }
            for tip in [&plan.before, &plan.after] {
                let (name, value) = tip.split_once(' ').ok_or_else(bad)?;
                validate(name)?;
                if !value.is_empty() {
                    roots.insert((self.hash_kind().parse(value)?, Some("commit")));
                }
            }
            let op = plan.op.ok_or_else(bad)?;
            if !matches!(
                op.action.as_str(),
                "track"
                    | "forget"
                    | "pick"
                    | "unpick"
                    | "rm"
                    | "mv"
                    | "restore"
                    | "branch"
                    | "branch rename"
                    | "branch delete"
                    | "switch"
                    | "merge"
                    | "cherry-pick"
                    | "rebase"
                    | "tag"
                    | "tag delete"
                    | "save"
                    | "amend"
                    | "unsave"
                    | "shelve"
                    | "unshelve"
            ) || op.before.keys().ne(op.after.keys())
                || !op.before.contains_key("HEAD")
                || (op.action == "unshelve") != op.consumes.is_some()
            {
                return Err(bad());
            }
            for values in [&op.before, &op.after] {
                for (name, value) in values {
                    validate(name)?;
                    if name == "HEAD" && value.is_none() {
                        return Err(bad());
                    }
                    if let Some(value) = value {
                        if let Some(target) = value.strip_prefix("ref: ") {
                            if !target.starts_with("refs/") || !values.contains_key(target) {
                                return Err(bad());
                            }
                        } else {
                            let id = self.hash_kind().parse(value)?;
                            if name.starts_with("refs/tags/") {
                                self.check_tip(name, id)?;
                                roots.insert((id, None));
                            } else {
                                roots.insert((id, Some("commit")));
                            }
                        }
                    }
                }
            }
            operations.insert(id, op);
        }
        for op in operations.values() {
            if let Some(id) = &op.consumes {
                if operations
                    .get(id.as_str())
                    .is_none_or(|s| s.action != "shelve")
                {
                    return Err(bad());
                }
            }
        }
        let mut state = Cursor::default();
        let apply = |state: &mut Cursor, id: &String| {
            operations
                .get(id.as_str())
                .ok_or_else(bad)?
                .update_shelf(state, id, true)
        };
        for id in &cursor.undo {
            apply(&mut state, id)?;
        }
        if state.shelf != cursor.shelf {
            return Err(bad());
        }
        for id in cursor.redo.iter().rev() {
            apply(&mut state, id)?;
        }
        Ok(())
    }
}
