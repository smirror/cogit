# Command line and completion

`cogit` without arguments suggests next steps. `cogit --help` groups commands
by daily work, learning Git storage, local transfers and maintenance. `cogit help restore` and
`cogit restore --help` describe the same options. Errors go to standard error
and return a nonzero status. If a file is in the way, move it aside, inspect
`cogit status` and retry; do not delete an unfamiliar lock or journal.

## Check which build you are running

The [implementation labs](internals.md) require 0.3.0 or later. Match the guides to the version you run. After `cargo build --locked` at the source root, compare `./target/debug/cogit --help` with `cogit --help` on your `PATH`. Use the same binary throughout a lab.

In a disposable repository, distinguish commands that inspect storage from commands that write it:

- `update-index --stats` only counts reads. `update-index --refresh` writes verified metadata; `write-tree --stats` still writes trees and can update the [index cache](staging.md).
- `commit-graph verify` checks an optional [history index](history.md); `commit-graph write` builds a single file and `commit-graph write --split` appends a layer. `pack-refs` compacts names, while `pack` adds an [object pack](objects.md) without removing old copies.
- `check --full` validates objects. `gc` previews a different [reachability calculation](check.md); `gc --apply` can permanently delete data. Neither `undo` nor `recover` reverses it.

## Try completion for this session

Build or install the binary first. The examples assume `cogit` is on `PATH`.
The generator writes only to standard output. You can inspect the script with
`cogit completions bash` or `cogit completions zsh` before sourcing it.

Bash:

```bash
eval "$(cogit completions bash)"
```

Zsh (initialize completion first if your shell hasn't already):

```zsh
autoload -Uz compinit && compinit -D
source <(cogit completions zsh)
```

Type `cogit uns` and press Tab to see the choices `unsave` and `unshelve` (press Tab again if needed). For persistent completion, place the generated
script in your shell's own completion directory (`_cogit` on Zsh's `fpath`)
and regenerate it after an upgrade. cogit never edits startup files.

## Which repository changes?

Only use trusted, local, bare Git practice peers. Specify a filesystem path on each call, not a URL. The peer can run its own hooks.

- `ls-remote PATH` reads HEAD and branches. `clone PATH NEW [--branch NAME]` makes one checkout in a directory that does not yet exist.
- `fetch PATH NAME` updates `refs/remotes/origin/NAME`, not your branch. Inspect it with `show refs/remotes/origin/NAME` before deciding how to integrate.
- `push PATH NAME` asks the peer to create or fast-forward its branch `NAME` to your **current** local tip. No force, deletion or automatic retry. Check `ls-remote` if the outcome is unknown.

See the [transfer and recovery exercise](internals-transfer.md) and [CLI study](usability.md).

## Compatibility

For the proposed [exit codes and output rules](compatibility.md#process-and-configuration), distinguish a parser error from a refusal after work has started. A nonzero exit does not prove that nothing was written.

Use `track`, `forget` and `save` for everyday work. Older `pick` (`add`),
`unpick` and `commit` remain accepted but hidden from the main list. Their
explicit staging semantics are unchanged: `commit` uses the index and `save`
respects real picks. Use `diff --cached` (`--staged`) to inspect them. Neither
new global settings nor local operations migrate an existing repository.
If Git started a merge in `.cogit`, finish or abort it with Git before using
`save` or `shelve`, even if all conflicts are resolved. At the repository root,
inspect `git --git-dir=.cogit --work-tree=. status` first.

`track` and `pick` refuse to import a nested checkout. Select other files
or ignore the untracked directory. On a case-insensitive filesystem, if a
tracked file was renamed only by case, review any picks, then `forget` the
old spelling and `track` the new one before saving.

See [staging](staging.md), [identity](config.md) and [undo](operations.md).
