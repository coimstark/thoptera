# gpui-component 0.13.0 with one upstream fix

This is not a fork and is not developed here. It is the published crate with one fix that its
authors have already merged and released.

- **Source:** `gpui-component` 0.13.0 from crates.io, SHA-256
  `e2e4f712c3556b092e2865b46ad21f24f991161420ecdba3ca86ad065c3e9406`, made from
  [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit) at
  `24bbe05a8345e463355792e6d070f2269aec2e7a`, folder `crates/component`.
- **Licence:** Apache-2.0, unchanged, in `LICENSE-APACHE`. The copyright stays with its authors.
- **Patch:** [longbridge/gpui-kit#4877](https://github.com/longbridge/gpui-kit/pull/4877), merged as
  `23e484cfb596912962733058e68114fd36fe22e5` and released in 1.1.0. It changes
  `src/input/overlay.rs`, `src/input/popovers/code_action_menu.rs` and
  `src/input/popovers/completion_menu.rs`, and nothing else in the source. Each of them says so in
  its first line.
- **Left out:** the crate's tests, their entries in `Cargo.toml`, and Cargo's generated files.

## Why

In 0.13.0 the menu of an editor and its list hold each other, so neither is ever released: about
50 KB stay in memory for each list of suggestions that was opened. Every published version of PRISM
UI, 0.5.0 included, asks for exactly `gpui-kit =0.13.0`, so a fixed version cannot be used, and no
upstream revision has both the version 0.13.0 and the fix.

## When to remove it

When a version of PRISM UI accepts `gpui-kit` 1.1.0 or later. Then delete this folder and the line
`gpui-component` under `[patch.crates-io]` in the root `Cargo.toml`, and run the `long::` journeys
again: they fail if the lists stay in memory. Do not put other changes here.
