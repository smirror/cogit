# Command line and completion

`cogit` without arguments suggests next steps. `cogit --help` groups commands
by daily work, learning Git storage, and maintenance. `cogit help restore` and
`cogit restore --help` describe the same options. Errors go to standard error
and return a nonzero status. If a file is in the way, move it aside, inspect
`cogit status` and retry; do not delete an unfamiliar lock or journal.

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
