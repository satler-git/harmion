# anti-webui-app (vendored)

Copy of `anti-webui-app` 0.1.0 from
`https://github.com/bea4dev/AntiWebUI` at rev
`6908e3119db4ecf7080f57de59870e083f2cbc98` (MIT OR Apache-2.0).

Changes from upstream:

- `src/runner.rs`: the runner no longer treats the program's first window
  specially and closes every window when it closes. Windows close independently
  in any order, the thread ends when the last window is closed, and
  `Command::Close` closes its target window normally. Folio Desktop relies on
  this to close any window while others stay open.
- `Cargo.toml`: flattened from workspace inheritance into a standalone
  manifest. The `anti-webui-*` dependencies point at the same upstream rev;
  default features are `wayland` and `x11`, while `macos`, `windows` and
  `video` are empty features so only the supported backends and dependencies
  are built.
- Upstream tests are not vendored.
