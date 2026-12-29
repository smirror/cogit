//! Plan recursive bases before combining any files. Virtual nodes have no
//! commit or tree IDs and never participate in checkout or conflict sessions.
use super::{
    best_bases, merge_snapshots, read, session, unique, Graph, ObjectId, Repository, Snapshot,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io;

const MAX_DEPTH: usize = 16;
const MAX_MERGES: usize = 64;

struct Step {
    base: usize,
    left: usize,
    right: usize,
    output: usize,
}

#[derive(Default)]
struct Plan {
    // A singleton names a real commit. A sorted prefix names the result of
    // folding exactly those commits, independent of tip order and timestamps.
    slots: BTreeMap<Vec<ObjectId>, usize>,
    steps: Vec<Step>,
}

impl Plan {
    fn slot(&mut self, ids: &[ObjectId]) -> usize {
        let next = self.slots.len();
        *self.slots.entry(ids.to_vec()).or_insert(next)
    }

    fn fold(
        &mut self,
        repo: &Repository,
        graph: &mut Graph,
        bases: &BTreeSet<ObjectId>,
        depth: usize,
    ) -> io::Result<usize> {
        if bases.len() <= 1 {
            return Ok(self.slot(&[unique(bases)?]));
        }
        if depth >= MAX_DEPTH {
            return Err(io::Error::other(
                "recursive merge base depth limit exceeded",
            ));
        }
        let mut prefix = Vec::new();
        let mut ids = bases.iter().copied();
        prefix.push(ids.next().unwrap());
        let mut left = self.slot(&prefix);
        for id in ids {
            prefix.push(id);
            if let Some(&slot) = self.slots.get(&prefix) {
                left = slot;
                continue;
            }
            // Each pending caller has one unrecorded step. Charge before
            // walking the graph, including across sibling subproblems.
            if self.steps.len() + depth >= MAX_MERGES {
                return Err(io::Error::other("recursive merge base work limit exceeded"));
            }
            // The virtual left parent's ancestors are the UNION of all
            // folded histories, not just the last commit's ancestors.
            let parents = &prefix[..prefix.len() - 1];
            let common = best_bases(repo, graph, parents, id)?;
            let base = self.fold(repo, graph, &common, depth + 1)?;
            let right = self.slot(&[id]);
            let output = self.slot(&prefix);
            self.steps.push(Step {
                base,
                left,
                right,
                output,
            });
            left = output;
        }
        Ok(left)
    }
}

pub(super) fn consolidate(
    repo: &Repository,
    graph: &mut Graph,
    bases: &BTreeSet<ObjectId>,
) -> io::Result<Snapshot> {
    if bases.len() <= 1 {
        return read(repo, unique(bases)?);
    }
    let mut plan = Plan::default();
    let root = plan.fold(repo, graph, bases, 0)?;
    // Validate every input first: a synthesized blob must not accidentally
    // repair missing data in a later input before we have inspected it.
    let mut snapshots = BTreeMap::new();
    for (ids, slot) in plan.slots {
        if let [id] = ids.as_slice() {
            snapshots.insert(slot, read(repo, *id)?);
        }
    }
    for step in plan.steps {
        let stages = merge_snapshots(
            repo,
            &snapshots[&step.base],
            &snapshots[&step.left],
            &snapshots[&step.right],
        )
        .map_err(|e| io::Error::other(format!("cannot build virtual merge base: {e}")))?;
        // Stage 1 can hold only one base version. Neither taking a side nor
        // treating conflict markers as input is a safe resolution here.
        if stages.keys().any(|(_, stage)| *stage != 0) {
            return Err(io::Error::other(
                "conflict in virtual merge base; refusing ambiguous merge",
            ));
        }
        snapshots.insert(step.output, session::resolved(stages)?);
    }
    Ok(snapshots.remove(&root).unwrap())
}
