# Configure your commit identity

[Feature guides](README.md) · [Repository](repository.md) · [Commits](commits.md)

Run these commands after `cogit init`. Replace the example name and email with the values you want recorded in commits. You can run them from any subdirectory of the worktree.

```sh
cogit config user.name "CoGit Demo"
cogit config user.email demo@example.com
cogit config --list
```

The output shows the two local settings:

```text
user.name=CoGit Demo
user.email=demo@example.com
```

| Command | Action |
| --- | --- |
| `cogit config user.name` | Read the saved name. `--get user.name` does the same thing. |
| `cogit config user.email you@example.org` | Set or replace the email for this repository. |
| `cogit config --unset user.email` | Remove the saved email. Set it again before committing. |
| `cogit config --list` | List only the saved identity fields, not environment overrides. |

## Which identity is recorded?

`commit`, `save`, `commit-tree`, and two-parent merges use the same identity rules. Both author and committer default to the saved name and email. A `GIT_AUTHOR_NAME`, `GIT_AUTHOR_EMAIL`, `GIT_COMMITTER_NAME`, or `GIT_COMMITTER_EMAIL` environment variable overrides only that field. For example, `GIT_AUTHOR_NAME='Another Author' cogit commit -m 'Record contribution'` changes the author name for that commit only. An explicitly empty value fails rather than falling back silently.

If a required field is missing, CoGit reports the setting and environment variable to supply. Verify the identity on a stored commit with `cogit cat-file -p HEAD`. Changing the local settings does not rewrite existing commits.

## Scope and safety

CoGit supports these two keys in the local `[user]` section of `.cogit/config`. It does not read or change `.git/config` or global Git settings, and does not support `--global`. Native Git can inspect the same file from the worktree root with `git --git-dir=.cogit config --local --get user.name`.

Config updates use an exclusive `.cogit/config.lock` and rename the complete file into place. Unrelated settings are preserved. If the same key appears more than once, reads return its last value but edits fail until you resolve the duplicates. Never remove a lock while another writer may be active.

[Implementation](../src/cmd/config.rs) · [Interoperability and safety tests](../tests/config.rs)
