//! Line comparison independent of repositories and patch formatting.

mod rename;
pub use rename::{rename_source, renames, Rename};

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, clap::ValueEnum)]
pub enum Algorithm {
    /// Shortest insert/delete script.
    #[default]
    Myers,
    /// Prefer unique common lines, even at the cost of a longer script.
    Patience,
}

/// Replace `old[edit.old]` with `new[edit.new]`. Empty ranges are meaningful:
/// an insertion has an empty old range and a deletion an empty new range.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Edit {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// Preserve LF, CRLF and the distinction between a final line and a final LF.
pub fn lines(bytes: &[u8]) -> Vec<&[u8]> {
    bytes.split_inclusive(|&b| b == b'\n').collect()
}

pub fn is_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

/// Ordered, coalesced replacements. The gaps between edits are equal slices.
/// Pass `&lines(base)` and `&lines(side)` to get zero-based line coordinates
/// for a merge. There is no text/binary policy at this level.
pub fn edits<T: Eq + Hash>(old: &[T], new: &[T], algorithm: Algorithm) -> Vec<Edit> {
    script(old, new, algorithm, |_| Some(())).unwrap()
}

/// As `edits` with Myers, but charge the caller's shared budget for the
/// subproblems, diagonals and equal runs visited. Never return a partial script.
pub fn bounded_myers<T: Eq + Hash>(
    old: &[T],
    new: &[T],
    remaining: &mut usize,
) -> Option<Vec<Edit>> {
    script(old, new, Algorithm::Myers, |cost| {
        *remaining = remaining.checked_sub(cost)?;
        Some(())
    })
}

fn script<T: Eq + Hash>(
    old: &[T],
    new: &[T],
    algorithm: Algorithm,
    mut charge: impl FnMut(usize) -> Option<()>,
) -> Option<Vec<Edit>> {
    let mut todo = vec![(0..old.len(), 0..new.len(), algorithm)];
    let mut result: Vec<Edit> = Vec::new();
    // Process the leftmost gap first without recursing on the process stack.
    while let Some((mut a, mut b, algorithm)) = todo.pop() {
        charge(a.len() + b.len())?;
        while !a.is_empty() && !b.is_empty() && old[a.start] == new[b.start] {
            a.start += 1;
            b.start += 1;
        }
        while !a.is_empty() && !b.is_empty() && old[a.end - 1] == new[b.end - 1] {
            a.end -= 1;
            b.end -= 1;
        }
        if a.is_empty() || b.is_empty() {
            if a.is_empty() && b.is_empty() {
                continue;
            }
            if let Some(last) = result
                .last_mut()
                .filter(|e| e.old.end == a.start && e.new.end == b.start)
            {
                last.old.end = a.end;
                last.new.end = b.end;
            } else {
                result.push(Edit { old: a, new: b });
            }
            continue;
        }
        if algorithm == Algorithm::Patience {
            let anchors = patience(&old[a.clone()], &new[b.clone()]);
            if !anchors.is_empty() {
                for (x, y) in anchors.into_iter().rev() {
                    let (i, j) = (a.start + x, b.start + y);
                    todo.push((i + 1..a.end, j + 1..b.end, algorithm));
                    a.end = i;
                    b.end = j;
                }
                todo.push((a, b, algorithm));
                continue;
            }
        }
        let (x, y) = middle(&old[a.clone()], &new[b.clone()], &mut charge)?;
        debug_assert!((x, y) != (0, 0) && (x, y) != (a.len(), b.len()));
        let (i, j) = (a.start + x, b.start + y);
        todo.push((i..a.end, j..b.end, Algorithm::Myers));
        todo.push((a.start..i, b.start..j, Algorithm::Myers));
    }
    Some(result)
}

/// Myers' linear-space bisection. Each frontier stores the furthest x on
/// diagonal k = x - y after d edits and a maximal run of matches. The back
/// frontier uses distances from the end, so its paired diagonal is n-m-k.
fn middle<T: Eq>(
    a: &[T],
    b: &[T],
    charge: &mut impl FnMut(usize) -> Option<()>,
) -> Option<(usize, usize)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let delta = n - m;
    let limit = (n + m + 1) / 2;
    let slot = |k: isize| (limit + 1 + k) as usize;
    let mut front = vec![-1; slot(limit + 1) + 1];
    front[slot(1)] = 0;
    let mut back = front.clone();
    for d in 0..=limit {
        for reverse in [false, true] {
            let (v, other) = if reverse {
                (&mut back, &front)
            } else {
                (&mut front, &back)
            };
            // No path deletes more than n or inserts more than m items.
            let lo = -d + 2 * (d - m).max(0);
            let hi = d - 2 * (d - n).max(0);
            for k in (lo..=hi).step_by(2) {
                let mut x = if k == -d || (k != d && v[slot(k - 1)] < v[slot(k + 1)]) {
                    v[slot(k + 1)]
                } else {
                    v[slot(k - 1)] + 1
                };
                let start = x;
                let mut y = x - k;
                while x < n && y < m {
                    let (i, j) = if reverse {
                        (n - 1 - x, m - 1 - y)
                    } else {
                        (x, y)
                    };
                    if a[i as usize] != b[j as usize] {
                        break;
                    }
                    x += 1;
                    y += 1;
                }
                charge(1 + (x - start) as usize)?;
                v[slot(k)] = x;
                // Odd distances meet after the forward step, even after the
                // reverse step. The first overlap lies on a shortest path.
                let depth = if reverse { d } else { d - 1 };
                let paired = delta - k;
                if reverse == (delta % 2 == 0)
                    && paired.abs() <= depth
                    && x + other[slot(paired)] >= n
                {
                    let (i, j) = if reverse { (n - x, m - y) } else { (x, y) };
                    return Some((i as usize, j as usize));
                }
            }
        }
    }
    unreachable!("deleting and inserting everything always connects the frontiers")
}

fn unique<T: Eq + Hash>(items: &[T]) -> HashMap<&T, Option<usize>> {
    let mut positions = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        positions
            .entry(item)
            .and_modify(|pos| *pos = None)
            .or_insert(Some(i));
    }
    positions
}

/// Longest increasing subsequence of right positions, in left input order.
/// Keep predecessor links: the final pile tops alone need not form a chain.
fn patience<T: Eq + Hash>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let left = unique(a);
    let right = unique(b);
    let mut pairs = Vec::new();
    let mut prev = Vec::new();
    let mut tops: Vec<(usize, usize)> = Vec::new();
    for (x, item) in a.iter().enumerate() {
        if left[item].is_none() {
            continue;
        }
        let Some(&Some(y)) = right.get(item) else {
            continue;
        };
        let pile = tops.partition_point(|&(value, _)| value < y);
        prev.push(pile.checked_sub(1).map(|p| tops[p].1));
        let top = (y, pairs.len());
        if pile == tops.len() {
            tops.push(top);
        } else {
            tops[pile] = top;
        }
        pairs.push((x, y));
    }
    let mut chain = Vec::with_capacity(tops.len());
    let mut next = tops.last().map(|&(_, i)| i);
    while let Some(i) = next {
        chain.push(pairs[i]);
        next = prev[i];
    }
    chain.reverse();
    chain
}
