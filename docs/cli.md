# Command line and completion

`cogit` without arguments suggests next steps. `cogit --help` groups commands
by daily work, learning Git storage, and maintenance. `cogit help restore` and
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

Type `cogit uns` and press Tab. For persistent completion, place the generated
script in your shell's own completion directory (`_cogit` on Zsh's `fpath`)
and regenerate it after an upgrade. cogit never edits startup files.

## Compatibility

Use `track`, `forget` and `save` for everyday work. Older `pick` (`add`),
`unpick` and `commit` remain accepted but hidden from the main list. Their
explicit staging semantics are unchanged: `commit` uses the index and `save`
respects real picks. Use `diff --cached` (`--staged`) to inspect them. Neither
new global settings nor local operations migrate an existing repository.
See [staging](staging.md), [identity](config.md) and [undo](operations.md).
