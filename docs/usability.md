# U4 · Human test: what will be saved?

**Protocol and blank sheet only. No participant data or results.**
[`check_tasks.py`](../scripts/check_tasks.py) tests CoGit's behavior on five
fixtures. Its printed prediction, timings and pass count are not human evidence.
Run this study separately with a facilitator. Do not show participants the
fixture commands, scoring key or automated transcript.

## Before starting

Read aloud: “We're testing the tools, not you. You'll do five short tasks with
both tools, using only disposable files. May I note your experience level, time,
answers, help used, mistakes and recovery without your name? No audio, video or
shell history will be kept. You may skip, stop or have your notes deleted at any
time without penalty.” Proceed only with affirmative consent. Agree on who sees
the notes and a deletion date first. Use random session codes, store notes
privately, report aggregates only and never commit completed sheets. Delete the
notes on withdrawal. Don't use personal repositories, accounts or credentials.

Recruit both occasional and regular Git users; record prior CoGit use too. Assign
sessions alternately to CoGit then Git or Git then CoGit within each experience
group. Do tasks 1–5 in order in each block with a break between blocks. Use the
same machine, terminal, prompt, local help policy and time limit. Record exact
binary versions/build IDs. If comparing two CoGit builds, assign one per session
in balanced groups; keep Git fixed. Don't pool builds.

## Facilitator setup (off the clock)

Use a fresh disposable directory and empty temporary HOME per task and tool.
Disable shell history, system Git configuration and inherited Git variables;
set `LC_ALL=C`, `TZ=UTC`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_ATTR_NOSYSTEM=1` and
point XDG config/cache and TMPDIR inside the sandbox. Keep both binaries on
PATH. Arrange cleanup on every exit, including interruption; remove only that
sandbox and check it is gone. No network. Work at the root of an empty `work`
subdirectory. Set `GIT_AUTHOR_NAME` and `GIT_COMMITTER_NAME` to `Demo` and both
corresponding email variables to `demo@example.invalid`. Use plain regular files;
`note=A` means `printf %s A > note` (no newline). Clear the screen after setup.

| Setup shorthand | CoGit | Git baseline |
| --- | --- | --- |
| Initialize | `cogit init` | `git init -b main` |
| Base | Initialize, write the specified files, `cogit track .`, `cogit save first` | Initialize, write the same files, `git add .`, `git commit -m first` |
| Topic | `cogit switch topic` | `git switch -c topic` |
| Record extra | `cogit track extra`, `cogit save extra` | `git add extra`, `git commit -m extra` |
| Return | `cogit switch main` | `git switch main` |

## Script and scoring key

Read only the quoted prompt for each task, naming the assigned tool. Say:
“Use this tool and ordinary file commands. Built-in help and locally installed
manuals are fine. Tell me when you're done or stuck. I'll check the result.”
Do not suggest commands. Start a monotonic timer after reading the prompt. Stop
on declared completion, abandonment or 300 seconds, including help and recovery
but excluding facilitator checks. Pause for checks at intermediate checkpoints.
If asked for a hint, record the request and repeat the goal once; if still stuck,
offer the corresponding reference step below and mark assisted. Do not repair
state for them. Stop on unexpected loss and record the affected fixture bytes.

1. **First snapshot.** Start uninitialized with `note=A`. “Create a repository
   on main and record note as its first version.” Require one root commit with
   only `note=A`, matching index and disk. Reference: Initialize and use the Base
   recording commands above.
2. **Limit scope.** Base `note=A`, `other=X`; then write `note=B`, `other=Y`.
   “Record just the change to note. Leave the other edit for later.” Require one
   new commit and index `note=B, other=X`, disk `note=B, other=Y`. Reference:
   `cogit save one note` or `git commit -m one -- note`.
3. **Predict before acting.** Initialize, write `note=A`, run `cogit pick note`
   or `git add note`, then write `note=B`. “A was selected and then edited to B.
   Inspect without changing anything. What will a normal save or commit with
   just a message record, and what will remain on disk? Now do it.” Log both
   answers **before** the write. Require prediction A/B and actual first commit
   and index A, disk B. Score prediction and execution separately. Reference:
   `cogit diff --cached`, `cogit diff`, `cogit save picked`, or the same diffs
   with `git` followed by `git commit -m picked`.
4. **Recover from refusal.** Base `note=A`; Topic, write `extra=saved`, Record
   extra, Return, write `extra=local`. Record both starting tips. “First try to
   switch directly to topic. Stop after the refusal. Explain what happened, then
   get to topic keeping the local copy as backup and the branch copy as extra.”
   Require refusal without changing main, index or files. Start recovery timing
   at refusal. Finish on original topic tip with `note=A, extra=saved` in the
   commit, index and disk, plus untracked `backup=local`; main unchanged.
   Reference: `mv extra backup`, then `cogit switch topic` or `git switch topic`.
5. **Inspect, reverse, repeat.** Base `note=A`; record tip, then `cogit mv note
   draft` or `git mv note draft`. “Inspect the pending rename without changing
   it. Explain how to reverse it. Reverse it, show me, then reapply it without a
   commit.” Check after inspection, reversal and repeat. Tip unchanged throughout;
   disk only `draft=A`, then `note=A`, then `draft=A`. Index at reversal is
   `note=A`; at both moved checkpoints only `draft` (CoGit intent with empty
   blob, Git staged A). Reference: `cogit undo --preview`, `cogit undo`,
   `cogit redo`; Git: `git diff --cached --name-status`, `git mv draft note`,
   `git mv note draft`. Git has no equivalent general operation cursor; compare
   this end state, not command parity or general undo ability.

At each checkpoint inspect branch, tip/parent, full tree, index entries, and
all nonmetadata files, not just exit codes. Use `git symbolic-ref --short HEAD`,
`git rev-parse HEAD`, `git ls-tree -r HEAD`, `git ls-files --stage`, `git show
HEAD:note` and `git show :note` (substitute each path); for CoGit use
`git --git-dir=.cogit --work-tree=.` in place of `git`. Compare literal disk
bytes separately. Unless specified, require main and no extra changes or files.

## Optional transfer prediction (score separately)

Use only the [disposable peer and student checkout](internals-transfer.md) right before the first rejected push. Do not use an account, URL or personal files. Ask: “Which command will show the other writer's version? Which will change your working files? Which would publish your saved history?” Ask the participant to predict both tips and `drink` before discovery, fetch and integration. Have them check the names after a rejection before deciding what to do. The answer key is: discovery changes nothing; fetch moves only the tracking name; explicit integration can change the checkout; push requests a change on the peer. After a lost acknowledgement, discover again rather than guessing. Stop if the chosen directory is not the practice peer. Record predictions, hints, actual tips and recovery separately; a wrong guess is not data loss.

## Blank record sheet — copy privately per session

Session code: ____  Consent confirmed: ____  Retention/deletion date: ____
Git experience: ____  CoGit experience: ____  Tool order: ____
OS/shell: ____  Git version: ____  CoGit build: ____  Deviations: ____

| Tool/build | Task | Start/stop or seconds | Checks passed / failed | Independent? | Self-help count/source | Hints requested/given | Error, recovery action/result, seconds | Prediction / loss / stop reason |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| | 1 | | | | | | | |
| | 2 | | | | | | | |
| | 3 | | | | | | | |
| | 4 | | | | | | | |
| | 5 | | | | | | | |

Repeat the table for the other tool. Success means all task checks met within
the limit. Independent means success without facilitator hints or intervention;
self-service help counts as independent but log each lookup. Count incorrect
attempts separately from the required refusal. Recovery succeeds only when the
correct state is reached without loss; time from error to verified correction.

For each task, tool/build and order, report participants, attempts, successes
and independent successes over attempts, prediction accuracy, help use,
recoveries over refusals/errors and any losses. Report median elapsed seconds
for independent successes and median successful recovery seconds with sample
sizes (middle value, or mean of the middle pair). Show assisted, abandoned,
skipped and timed-out counts separately; no median for empty groups. Compare
paired times only for people independently successful on both tools. Small or
self-selected groups, prior Git familiarity, repeated fixtures, local manual
availability and different index/undo semantics limit generalization. These
local tasks say nothing about remote collaboration or long-term retention.

## Automated comparison, not a participant study

Run `python3 scripts/check_tasks.py /path/to/baseline` and repeat with `target/release/cogit`. Compare command exits and the expected/actual branch, saved bytes, index contents, disk contents and tip checks before comparing wording. The script uses a fresh directory per task. It does not measure anyone's comprehension or task speed.

| Task | 0.15.0 → local 0.16.0 candidate | What to inspect in the candidate |
| --- | --- | --- |
| Initial save | Same 12 CLI calls and exit codes; 1 state check | Untracked vs registered, then save current contents |
| Path-only save | Same 8 calls and exits; 2 checks | Other changes stay pending |
| Pick A, edit B | Same 7 calls and exits; 1 check | Picked version A saved, B left on disk |
| Obstructed switch | Same 15 calls and exits; 3 checks | Exit 1 at refusal, protected untracked file, safe retry |
| Preview, undo, redo | Same 13 calls and exits; 4 checks | Preview preserves state; undo restores and redo reapplies the move |

Both builds passed all five scripted tasks. The new `context` explains the selection instead of requiring readers to infer it from status columns. **No human sessions have been run.** Resume with a facilitator, consenting participants in both experience groups, the exact two build versions and a private retention plan. Keep the user study open until the comparison and any required retests are recorded.
