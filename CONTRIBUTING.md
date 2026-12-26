# Contributing

Three repositories work together. Changes go where the code is:

| You want to change | Repository |
|---|---|
| Windows, menus, the editor, the grid, packages | this one |
| A database driver, generated SQL, transfer, backup, stored connections | [DBX](https://github.com/t8y2/dbx). Send it there first. Our branch with changes that DBX does not have yet is [`thoptera` in coimstark/dbx](https://github.com/coimstark/dbx/tree/thoptera) |
| The Tibero client | [coimstark/tibero-rs](https://github.com/coimstark/tibero-rs) |

[`docs/upstream-sync.md`](docs/upstream-sync.md) shows how to work on the app and the engine together.

## Before a pull request

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test --lib
cargo test --test integration     # needs PostgreSQL and Redis programs, see docs/testing.md
```

- Open an issue before a large change.
- A fix comes with a test that fails without it.
- Say what you ran and what you did not. A skipped test did not pass.
- Use databases with invented data, also in screenshots.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org).

[`docs/architecture.md`](docs/architecture.md) describes the code, [`AGENTS.md`](AGENTS.md) the rules that coding agents follow here.

Contributions are under the [Apache-2.0](LICENSE) licence.
