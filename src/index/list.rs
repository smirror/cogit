//! `ls-files` reads the index, not the worktree. In particular a
//! skip-worktree entry still has a name even when its file is absent.
use super::{Loaded, Record, Snapshot, Stages, Tracked};
use crate::object::tree::quote_name;
use crate::repository::Repository;
use std::io::{self, Write};

#[derive(clap::Args, Default)]
pub struct ListFiles {
    /// Show collapsed directories instead of their skipped files.
    #[arg(long)]
    sparse: bool,
    /// Include mode, object ID and stage.
    #[arg(short = 's', long)]
    stage: bool,
    /// Only show conflict stages (implies --stage).
    #[arg(short = 'u', long)]
    unmerged: bool,
    /// Label cached (H), skipped (S) and unmerged (M) paths.
    #[arg(short = 't')]
    tag: bool,
    /// Include cached stat fields and flags after each path.
    #[arg(long)]
    debug: bool,
    /// Print raw paths separated by NUL.
    #[arg(short = 'z')]
    nul: bool,
}

impl ListFiles {
    pub fn run(&self, repo: &Repository) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let state = Loaded::load(repo)?;
        let records = if self.sparse {
            state.physical()
        } else {
            state.records.as_slice().into()
        };
        for r in records.iter() {
            if self.unmerged && r.stage == 0 {
                continue;
            }
            if self.tag {
                let label = if r.skip {
                    b'S'
                } else if r.stage != 0 {
                    b'M'
                } else {
                    b'H'
                };
                out.extend([label, b' ']);
            }
            self.entry(&mut out, &r.path, r.stage, r.file)?;
            if self.debug {
                debug(&mut out, r)?;
            }
        }
        Ok(out)
    }

    fn entry(&self, out: &mut Vec<u8>, path: &[u8], stage: u8, file: Tracked) -> io::Result<()> {
        if self.stage || self.unmerged {
            write!(out, "{:0>6} {} {stage}\t", file.mode.raw(), file.id)?;
        }
        if self.nul {
            out.extend_from_slice(path);
            out.push(0);
        } else {
            quote_name(out, path)?;
            out.push(b'\n');
        }
        Ok(())
    }
}

fn debug(out: &mut Vec<u8>, r: &Record) -> io::Result<()> {
    let [cs, cn, ms, mn, dev, ino, _mode, uid, gid, size] =
        std::array::from_fn(|i| super::number(&r.stat[i * 4..]));
    // Git displays flags without the on-disk pathname length, with the
    // extended flags in the upper half of the word.
    let (flags, extra) = r.flags();
    let flags = u32::from(flags & !0xfff) | (u32::from(extra) << 16);
    writeln!(out, "  ctime: {cs}:{cn}")?;
    writeln!(out, "  mtime: {ms}:{mn}")?;
    writeln!(out, "  dev: {dev}\tino: {ino}")?;
    writeln!(out, "  uid: {uid}\tgid: {gid}")?;
    writeln!(out, "  size: {size}\tflags: {flags:x}")
}

// Merge recovery fingerprints depend on this exact logical representation,
// independent of compression, stat data and command-line presentation flags.
pub fn list_stages(entries: &Stages, stage: bool, nul: bool) -> io::Result<Vec<u8>> {
    let rows = entries.iter().map(|((p, n), f)| (p.as_slice(), *n, *f));
    list(rows, stage, nul)
}

pub fn listing(entries: &Snapshot, stage: bool, nul: bool) -> io::Result<Vec<u8>> {
    let rows = entries.iter().map(|(p, f)| (p.as_slice(), 0, *f));
    list(rows, stage, nul)
}

fn list<'a>(
    rows: impl Iterator<Item = (&'a [u8], u8, Tracked)>,
    stage: bool,
    nul: bool,
) -> io::Result<Vec<u8>> {
    let options = ListFiles {
        stage,
        nul,
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut hash = None;
    for (path, n, file) in rows {
        hash.get_or_insert(file.id.kind()).check(file.id)?;
        options.entry(&mut out, path, n, file)?;
    }
    Ok(out)
}
