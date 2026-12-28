# DBX, our fork and Thoptera

| Repository | Holds |
|---|---|
| [`t8y2/dbx`](https://github.com/t8y2/dbx) | DBX itself |
| [`coimstark/dbx`](https://github.com/coimstark/dbx) | A GitHub fork. `main` follows DBX. The branch `thoptera` adds our engine changes, one commit for each subject |
| [`coimstark/tibero-rs`](https://github.com/coimstark/tibero-rs) | The Tibero SDK, used from crates.io |
| `coimstark/thoptera` | This application. It uses the engine as a Git dependency pinned to one commit of `coimstark/dbx` |

A change to a driver, SQL generation, a transfer or anything else in the engine is made in the fork, never here. A change to the interface is made here.

## Working on both

Put this in your own Cargo configuration (`~/.cargo/config.toml` or a folder above both checkouts), never in this repository. To use it once, keep it in a file and pass `--config FILE` to `cargo`, and to `cargo nextest run` after `run`: what stands before `nextest` does not reach the build.

```toml
[patch."https://github.com/coimstark/dbx"]
dbx-core = { path = "/path/to/dbx/crates/dbx-core" }
# … one line for each dbx crate in Cargo.toml
```

When the engine change is pushed to the fork, pin it here:

```bash
sed -i '' "s/OLD_COMMIT/NEW_COMMIT/g" Cargo.toml     # every DBX line names the same commit
cargo update -p dbx-core
```

Do not rewrite a commit of `thoptera` that a commit of this repository names. Cargo could no longer fetch it.

## Taking over a newer DBX

1. In the fork: `git fetch upstream && git switch thoptera && git merge vX.Y.Z`. Drop our version of what DBX has accepted.
2. Run the engine's checks there: `node --test scripts/core-architecture.test.mjs`, `node scripts/sync-connection-types.mjs --check`, `RUST_MIN_STACK=33554432 cargo test -p dbx-core --lib`, and `cargo check -p dbx-cli -p dbx-mcp -p dbx-web`.
3. Compare the `[patch]` tables of DBX's `Cargo.toml` with ours. Cargo ignores the patches of a dependency, so the ones the drivers need are repeated in our `Cargo.toml`. Left out on purpose: those for Tauri, and those that keep Windows 7 working (`ctor`, `dirs-sys`, `pageant`).
4. Pin the new commit here, run the tests, and update [`upstream-baseline.md`](upstream-baseline.md) and [`feature-parity.md`](feature-parity.md).

Cargo prints an error about `plugins/sdk/cli/templates/…/Cargo.toml` when it reads the fork for the first time. That file is a template of DBX and not a package; the build continues.

## Our changes to the engine

`git log v0.6.85..thoptera` in the fork lists them. Upstream gets the ones that are useful to DBX as small pull requests; the state is in [`ledger.md`](ledger.md).
