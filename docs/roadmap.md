# Roadmap and maintenance

[Feature guides](README.md) · [Changelog](../CHANGELOG.md) · [Supported formats](../README.md#compatibility)

## Milestones

- **0.1 — read the storage.** The [original learning plan](https://github.com/smirror/cogit/issues/30) covered loose objects, refs, the index, local branches and whole-file merges. Git can inspect the resulting repository with `--git-dir=.cogit`.
- **0.2 — work with it.** Register files once, save selected changes, move and restore paths, inspect history and manage names. Practice recovering from a mistaken operation, setting work aside and checking storage without changing it. Configure the CLI independently of Git.
- **Next — implement the internals.** Follow the [implementation labs](internals.md) from the index through replay. The goal is to explain why a VCS needs each structure by building it and comparing the result with Git. Maintenance still prioritizes reproducible data-loss reports, interruption tests, diagnostics, compatibility, dependency updates and executable examples. No release date is promised.

## Maintenance policy

Use the latest published version in a practice repository. Older tags remain
available for study; fixes target `main` and ship under a new version. We keep
`track` / `forget` / `save` and the [compatibility commands](cli.md) working.
A change that affects existing data must explain the format, migration and
recovery implications. For a bug report, include your OS, cogit and Git versions
and a minimal reproduction with disposable files. Never post private objects.

Contributors should include a focused regression test, a failure case for any
write operation and an English guide update. Run the [same checks as CI](testing.md)
before proposing a change. Releases use Cargo and GitHub tags; verify the CLI
version against the tag and the tested `main` commit.

This is a teaching tool for local repositories, not a Git replacement or a
backup system. Packfiles, line merges and linear rebase are now local learning
topics, not a commitment to implement every Git mode. Networking, a database
and background maintenance remain out of scope. We prefer small examples whose
bytes and failure modes can be compared directly with Git.
