# A branch across a pipe: local Git transfers

**Question:** If someone publishes a save while you are working, which bytes should change when you fetch? Predict the values of `HEAD`, `refs/remotes/origin/main` and the peer's `refs/heads/main` at each step below. A name is local to one repository; identical objects have identical IDs on both sides.

## Scope and prerequisites

Use **trusted, idle, disposable local bare Git repositories**. The peer runs its own Git config and hooks with your privileges. Do not point this at a downloaded bare directory, a real shared repository or an untrusted path. CoGit does not run a daemon, open a network connection or accept a URL. Use a recent Git with protocol v2, a configured practice identity for both CLIs, Bash and the matching build on `PATH`. For a self-contained run, from the source root use `python3 scripts/check_internals.py --only transfer`. It builds the CLI, isolates HOME and the repositories, sets identities, runs the exercise and fault checks and removes the fixtures.

| Command | What moves | What does not move |
| --- | --- | --- |
| `cogit ls-remote PATH` | Nothing. Show the default HEAD and branch IDs, including an unborn symbolic target. | No checkout or local repository required. |
| `cogit clone PATH NEW [--branch NAME] [--ref-format files\|reftable]` | A new checkout of one branch, including its history, index and tracking ref. An empty peer with a known default creates an unborn branch. | Never reuse a destination. No other branches, tags, remote URL or identity are installed. |
| `cogit fetch PATH NAME` | Install verified objects and create or fast-forward `refs/remotes/origin/NAME`. | No merge, checkout, local branch movement, pruning or staging. |
| `cogit push PATH NAME` | Create or fast-forward `refs/heads/NAME` on the peer **from the current local branch tip**, even if its name differs. | Never send unsaved edits. No automatic tracking update, force, deletion or retry. |

`NAME` is a short branch, not a refspec. `origin` is a fixed **local namespace**, not a remembered address. Use one peer per checkout. Check the path and branch each time. Inspect the entire ancestry before sharing: a file removed in a later commit still occurs in history. CoGit does not send unrelated branches, unreferenced objects, shelves or operation records.

## Capstone: create, edit, rescue, reconcile

Start in an **empty disposable directory**. The example uses `git push` only between two new local directories to establish the independent writer. The final Git clone uses the protocol rather than hard links.

```sh
export GIT_ALLOW_PROTOCOL=file
mkdir writer
git init -q -b main writer
git init -q --bare -b main peer.git
printf 'base\n' >writer/menu
git -C writer add menu
git -C writer commit -qm base
git -C writer push -q ../peer.git main
base=$(git --git-dir=peer.git rev-parse main)
cogit ls-remote peer.git
cogit clone peer.git student
cd student
g() { git --git-dir=.cogit --work-tree=. "$@"; }
peer() { git --git-dir=../peer.git "$@"; }
test "$(g rev-parse HEAD)" = "$base"
printf 'soup\n' >recipe
cogit track recipe
first=$(cogit save draft)
printf 'soup and bread\n' >recipe
edited=$(cogit amend menu)
test "$first" != "$edited"
mv recipe ../misplaced
cogit restore recipe
cmp recipe ../misplaced
test "$(g show HEAD:recipe)" = 'soup and bread'
printf 'tea\n' >../writer/drink
git -C ../writer add drink
git -C ../writer commit -qm drink
git -C ../writer push -q ../peer.git main
other=$(peer rev-parse main)
if cogit push ../peer.git main; then echo 'expected rejection' >&2; exit 1; fi
test "$(peer rev-parse main)" = "$other"
test "$(g rev-parse refs/remotes/origin/main)" = "$base"
cogit fetch ../peer.git main
test "$(cogit rev-parse refs/remotes/origin/main)" = "$other"
test "$(g rev-parse HEAD)" = "$edited"
test ! -e drink
cogit show refs/remotes/origin/main
cogit rebase refs/remotes/origin/main
test "$(g rev-parse 'HEAD^')" = "$other"
test "$(cat drink)" = tea
cmp recipe ../misplaced
final=$(g rev-parse HEAD)
cogit push ../peer.git main
test "$(peer rev-parse main)" = "$final"
test "$(g rev-parse refs/remotes/origin/main)" = "$other"
cogit fetch ../peer.git main
test "$(g rev-parse refs/remotes/origin/main)" = "$final"
cogit check --full
g fsck --strict
peer fsck --strict
cd ..
git clone -q --no-local peer.git witness
test "$(git -C witness rev-parse HEAD)" = "$final"
cmp witness/menu writer/menu
cmp witness/recipe misplaced
cmp witness/drink writer/drink
git -C witness fsck --strict
```

**Observe:** after fetch the remote-tracking name points to `other`, but the index and worktree still describe `edited`. Only the explicit [rebase](internals-replay.md) brought in `drink` and gave the unpublished commit a new parent and ID. Rebase here is a choice for a **private linear series**, not a recipe for rewriting shared history. Publishing that result did not advance the local tracking name. The last fetch did. The independent clone checks what actually crossed the pipe; local `fsck` alone cannot tell you that. If running manually, keep only your notes and discard your own disposable fixture after checking the paths.

## Follow the implementation

1. [Local service](../src/transport/peer.rs): check the path and bare, non-shallow, non-promisor layout. Git supplies the two server processes over stdin/stdout. Local Git metadata checks reject unsupported layouts and symbolic push targets. The client does not invoke Git's clone, fetch, push or index-pack commands.
2. [Framing](../src/transport/packet.rs): four hexadecimal bytes count the header too. `0009done` followed by LF carries five bytes; `0000` flushes, `0001` separates sections. A short read is not a flush. [Protocol v2](https://git-scm.com/docs/protocol-v2) negotiates `ls-refs`, object format and `fetch`. Send one `want`, optionally the verified previous tracking tip as `have`, and `done`. Channel 1 carries pack bytes, not text; channel 2 is progress and channel 3 is an error.
3. [Quarantine](../src/pack/wire.rs): check PACK v2 framing, trailer, inflation and delta dependencies before writing objects. A queue resolves forward ID references and earlier offsets without borrowing outside bases. [Graph validation](../src/transport/graph.rs) follows every parent, tree and blob from the advertised commit. It checks object types and canonical bytes, counts repeated subtrees, rejects missing history and avoids installing unrelated objects. Only then write loose objects, verify the resulting graph and update the tracking name against its old value. A late failure can leave validated, unreferenced objects, never a reason to run Git pruning.
4. [Clone](../src/transport/clone.rs): populate a private sibling, verify the HEAD, index, files and store, sync children before parents and publish via a no-replace rename. An interrupted process may leave a `.cogit-clone-*` directory. A late directory-sync error can leave a visible destination. Inspect it before trying again. Do not remove an unfamiliar directory.
5. [Push](../src/transport/push.rs) uses the separate [receive-pack protocol](https://git-scm.com/docs/gitprotocol-pack), **not v2 fetch in reverse**. Check the advertised old ID is an ancestor, then pack the current tip's reachable set minus the old tip's set. Send old ID, new ID, destination and capabilities. Require unpack success and a matching per-ref `report-status`. A refusal leaves the peer tip unchanged, but Git may retain objects. If confirmation is lost, the update may already have happened: compare `cogit ls-remote PATH` with `cogit rev-parse HEAD` before deciding what to do. Never retry blindly.

The graph walk visits unique objects and their edges using ordered maps. Its cost is not just the changed bytes: validating `have` also reads the old history, and local packed reads can reload a pack. The teaching client bounds the entire canonical history and an expanded checkout to 128 MiB each, with at most 500,000 objects and 500,000 expanded entries, a 256 MiB transfer ceiling and 64 delta levels. These are limits, not memory or latency guarantees. SHA-1 and SHA-256 are separate sessions; a mismatched pair refuses rather than converting. Use [a separate copy](internals-convert.md) to change hashes. No thin packs, shallow or partial history, signed commits, submodules or unsupported checkout paths.

## Failure exercise and review

[The fault lab](../scripts/lab_transfer.py) relays real local Git packets. It discards a successful push report, damages a received pack and moves a tracking ref just before publication. The client must distinguish *outcome unknown* from rejection, reject damaged data and preserve the newer ref. Inspect [the four-format matrix](../tests/local_transfer.rs) and [boundary cases](../tests/transfer_boundaries.rs). Why is an old-ID comparison necessary even after an ancestry check? Why can it not identify a symbolic destination by itself?

**N5 decision: keep real networking out of scope.** Local pipes isolate protocol semantics and make the failures above reproducible. They do not test endpoint identity, authentication, timeouts or unreliable links. Before adopting a network transport, separately design endpoint verification, cancellation and resource bounds, existing credential-provider integration, log redaction and safe reconciliation after disconnects. No network service is needed for the course.
