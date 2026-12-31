# Track files and save changes

[Feature guides](README.md) · [Quick start](../README.md#quick-start) · [Commit internals](commits.md)

Use a separate practice repository for this exercise, not the one for [Objects](objects.md). After `init` and [identity setup](config.md), register each new file once. There is no need to select it again after you edit it.

```sh
printf 'draft\n' > note
cogit track note
printf 'ready\n' > note
cogit diff
cogit save 'First version'
```

The save records `ready`, not `draft`. `track` stores a path and mode, not the file contents. A new file you never tracked is **not** included, even if it is in the same directory.

## Choose the scope of a save

```sh
printf 'change\n' >> note
printf 'another file\n' > extra
cogit track extra
cogit save 'Just the note' note
cogit
cogit save 'Add extra'
```

With no paths, `save` includes tracked edits, new registrations, removals and executable-bit changes across the whole repository, even from a subdirectory. To limit the save, put one or more tracked paths after the message. `cogit save 'This directory' .` saves only this directory and descendants. In the example, `cogit` still lists `extra` after `Just the note`; the next save includes it. An untracked file named explicitly is an error, not permission to start tracking it.

`track .` registers the files present under the current directory now. `track -A` covers the repository. Check the [ignore rules](staging.md#ignore-rules) before using either. New files created later still require `track`. Paths are literal; absolute paths, `..`, metadata paths and symlinks are not supported.

## Stop tracking without deleting a file

```sh
cogit forget extra
cogit diff
cogit save 'Stop tracking extra'
test -f extra
```

`forget` removes a path from future saves while keeping the local file. If already saved, its removal is recorded on the next save. `track extra` reverses the decision while the file exists. `forget` is not an ignore rule: `track .` can register that file again. It also does not erase earlier history. Use `rm` instead if you mean to delete an unchanged tracked file from disk too.

If you delete a previously saved file outside cogit, `save` normally records the deletion. Use [restore](restore.md) before saving to bring it back. If a *newly* tracked file disappears before its first save, recreate it or use `forget` to cancel tracking.

A file hidden by [sparse checkout](internals-sparse.md) is different: `save` keeps its indexed version even though the file is absent. Use `cogit sparse-checkout disable` to bring skipped files back.

## Existing picks

An older `pick` or `add`, or native Git staging, can leave a specific version in the index. When the overview says **Picked for save**, `save` records that snapshot, not later edits. Review it with `diff --cached`. After saving, further edits use the normal tracking workflow. `commit -m` always records the index only. A pending removal alone does not select compatibility mode. Neither does picking a file that still matches HEAD: if that is the only pick and you then edit the file, `save` records the edit. It is the [difference between the index and HEAD](../src/stage.rs), not a record of invoking `pick`, that matters.

`save` with existing picks refuses a path list. It also refuses to mix picked versions with new registrations. If both are present, inspect the versions before using `unpick <path>` on the staged paths. That drops their staged copies and leaves working files untouched; use `track` again for any new files you want to include. See [the index exercise](staging.md) for details.

## What Git sees

New registrations use Git's intent-to-add flag, like `git add -N`, with the empty blob ID. They are not empty files in the commit. The default index switches from v2 to v3 for intent-to-add or skip-worktree flags. [Index v4](staging.md#on-disk) also supports both flags. A [split index](staging.md) can store entries in a separate base; `ls-files --stage` still shows the combined result. `save` updates the index and branch under locks with a [recovery journal](recovery.md); it does not rewrite working files.

[Tracking implementation](../src/stage.rs) · [Git interoperability tests](../tests/tracking.rs)
