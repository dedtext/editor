# How to contribute to `tally`

The README is a guide to installing and using the tool.  
Only maintainers edit the README.

[docs/design.md](docs/design.md) explains how counting is split across threads. [docs/release.md](docs/release.md) lists the release steps.

    make test     # every test through nextest
    make lint     # clippy and rustfmt --check
    make bench    # the counting benchmarks in release

## Tests

`make test` runs every test in the workspace.

  - A new test keeps to its own files:
    - it writes below `TMPDIR`, in a folder of its own
    - it never reads the user's home directory
  - A test of the CLI runs the built binary, not `main` directly.

`make bench` is not a gate. Run it after a change to performance, and report its output.

## Commits

A commit message is one line of at most 72 characters.

1. Start with `type(scope): `, where the type is one of `feat`, `fix`, `perf` or `docs`.
2. Say what the change does, not how.
3. Leave out the body.

### Branches

Work on a branch of your own and rebase it onto `main` before you open a pull request. **Never** force-push `main`.

#### Releases

A release is tagged from `main` only, by a maintainer.
