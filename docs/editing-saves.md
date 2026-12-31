# Edit the last local save

[Feature guides](README.md) · [Track and save](tracking.md) · [History](history.md) · [Recovery](recovery.md)

Use these commands only on **unpublished** commits. cogit cannot tell whether someone else already has a copy. If the commit is shared, make a new `save` instead.

| Goal | Command | What changes |
| --- | --- | --- |
| Inspect the last save | `cogit show` | Nothing. Shows the commit and its diff. |
| Review edits since then | `cogit diff` | Nothing. Shows pending tracked changes. |
| Include those edits in the last save | `cogit amend` | Replaces the commit, keeping its message. |
| Replace the message too | `cogit amend "New message"` | Includes **all tracked edits** and replaces the message. For a message-only change, first check that `cogit diff` is empty. |
| Take back the last save | `cogit unsave` | Moves the branch back one commit. Keeps files and tracking choices. |

## Try it

Use a fresh practice repository after `init` and [identity setup](config.md). This exercise is separate from the numbered Git internals walkthrough.

```sh
printf 'draft\n' > note
cogit track note
original=$(cogit save 'First version')
printf 'ready\n' > note
cogit diff
cogit amend 'Corrected version'
cogit show
cogit show "$original"
```

The first `show` displays `ready`. The second displays the original `draft`. The new commit keeps the original author, author timestamp and parent list (empty for this first save). It uses the current committer identity. A blank replacement message or an amendment that changes neither files nor message is rejected.

```sh
printf 'later edit\n' >> note
cogit unsave
cogit
cogit diff
cogit save 'Fresh start'
```

The last save was the first commit on this branch, so `unsave` leaves the branch with no commits. `note` is still tracked, including the later edit. The next `save` reads it from disk. With a longer history, `unsave` moves to the first and only parent. It never checks out the parent's files. A forgotten path stays untracked, even when that parent contains it.

## Find the original save

Before moving the branch, cogit retains the old commit under `refs/cogit/backup/<old-id>`. These local refs are not branches and are not automatically removed. They retain old contents, so rewriting a commit does **not** erase its data. List the backups from the repository root with `git --git-dir=.cogit for-each-ref refs/cogit/backup/`.

To keep the original version from the exercise as a separate branch, without switching or replacing an existing branch:

```sh
old=$(cogit rev-parse "refs/cogit/backup/$original")
cogit update-ref refs/heads/rescue "$old" 0000000000000000000000000000000000000000
cogit show rescue
```

The forty zeroes require `rescue` to be absent in this default SHA-1 example. Use 64 zeroes for SHA-256. See [conditional ref updates](history.md#update-a-ref-conditionally).

## When an edit is refused

`amend` and `unsave` require a local branch with a root or single-parent commit. They refuse merge tips, detached HEAD, symbolic branch aliases and [existing picks](tracking.md#existing-picks). Other branches pointing at the original commit do not move. This checkout also supports [packed refs](internals-refs.md) and a separate [cherry-pick and linear rebase lab](internals-replay.md) for unpublished history. If a write is interrupted, follow the [recovery procedure](recovery.md) before trying again.
