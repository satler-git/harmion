## Environment

- The session runs inside the user's Wayland session (niri): `WAYLAND_DISPLAY`,
  `XDG_RUNTIME_DIR`, `niri msg` and `grim` are available. Summon the HUD with
  `mote-hud toggle` and check it on screen, not only through `--snapshot`.
- The host provides KVM. `nix develop .#android` includes the emulator and a
  system image; if `/dev/kvm` is hidden by the file sandbox, rerun that command
  with full file access.

## Documentation

- The index is [docs/README.md](docs/README.md). A document that is not listed there does not exist.
- Work items are referenced by their ID in [docs/roadmap.md](docs/roadmap.md) (`D-` decision, `S-` spike, `W-`/`M-`/`L-`/`C-`/`A-`/`P-`/`T-` work). Do not use the word `Phase`.
- The specification is [docs/core/requirements.md](docs/core/requirements.md); API contracts are [docs/core/app-api.md](docs/core/app-api.md) and [contracts/](contracts/); the implementation ledger is [docs/records/implementation-review.md](docs/records/implementation-review.md).
- Records under `docs/records/` are append-only. Move decisions into the design documents.

## Nix

`flake.nix` is the source of truth for the toolchain. Do not rely on host-installed rustc/JDK/NDK; run everything through the devShells.

```sh
nix develop              # rustc/cargo/clippy/rustfmt (wasm32 std), node/npm, python3, C toolchain
nix develop .#android    # JDK, NDK, Gradle
nix develop .#cranelift  # nightly + rustc_codegen_cranelift (faster debug test runs)
nix build .#harmiond .#harmion .#harmion-admin .#mote .#mote-hud
```

- Keep `flake.nix` and `flake.lock` tracked by git.
- native ships only through the flake. Do not attach binaries to GitHub Releases.
- To install from a working tree, use `--from-local .`; only git-tracked files are built.
- `wiki-gui` needs `WIKI_SANS_FONT` / `WIKI_MONO_FONT` at build time. Always set them in the Nix package.

## Tests

Run Rust tests with `cargo nextest run`, not `cargo test`. Both dev shells carry
`cargo-nextest`; it gives every test its own process and runs the test binaries
in parallel, so a test that aborts cannot take its neighbours down with it.

```sh
cargo nextest run --workspace --locked
cargo nextest run -p harmion-node --locked
cargo nextest run --workspace --locked -E 'test(sigterm)'
```

- nextest stops at the first failure like `cargo test`; add `--no-fail-fast` to
  run the rest and see every failure.
- Test binaries run concurrently, so a timing-sensitive test can fail only in a
  workspace run. Re-check it with `cargo nextest run -p <crate> --test <binary>`
  before treating it as a real failure.
- `apps/admin/build.rs` asserts `apps/admin/ui/node_modules`, so
  `npm ci --prefix apps/admin/ui` has to run before a workspace run — the same
  requirement as `cargo test --workspace`.

`nix develop .#cranelift` swaps the stable toolchain for a nightly one with the
`rustc_codegen_cranelift` backend, which compiles debug builds faster:

```sh
nix develop .#cranelift --command cargo nextest run -p harmion-domain
```

That shell exports `RUSTFLAGS=-Zcodegen-backend=cranelift` and keeps its
artifacts in `target/cranelift`, so it never invalidates the default `target/`.
The backend does not support every crate; when a build fails there, retry it in
the default shell before investigating.

## UI Copy Policy

- Every visible text element must serve a concrete user need. Text is not decoration.
- Prefer self-explanatory interaction design over explanatory copy.
- Do not describe what is already apparent from the layout, controls, icons, labels, or surrounding context.
- Do not add subtitles, taglines, introductory paragraphs, or section descriptions by default.
- Do not expose implementation details, design intentions, or product requirements through UI copy.
- Use the shortest wording that preserves meaning.
- Prefer contextual help or progressive disclosure over permanently visible explanations.
- Preserve necessary accessibility labels, error messages, warnings, and instructions for non-obvious interactions.
- Before finalizing a UI, review every visible string. If removing it does not reduce usability, remove it.

When in doubt, omit the text rather than inventing copy.

Source and audit results: [docs/ops/ui-copy.md](docs/ops/ui-copy.md).

## Android production-signed dev install

Use `android/scripts/install-dev-app.sh` to install a **production-signed dev build**
(the debug variant signed with the production release key). This keeps the existing
app data when updating a production-signed install. The ordinary debug APK has a
different signature and will fail with `INSTALL_FAILED_UPDATE_INCOMPATIBLE`.

The script reads the release keystore through the 1Password desktop integration.
In a sandboxed agent session, run it with **escalated / full file access**. Without
that, the 1Password CLI cannot write `/run/user/1000/op-daemon.pid` or reach the
desktop app, and fails with errors such as:

```text
couldn't start daemon: open /run/user/1000/op-daemon.pid: read-only file system
[ERROR] connecting to desktop app: cannot connect to 1Password app
```

Example (run the whole command with `danger-full-access`):

```sh
nix develop .#android --command bash -lc \
  './android/scripts/install-dev-app.sh --app mote --device 192.168.0.8:40345 --skip-rust'
```

The script signs and installs `target/prod-signing/mote-debug-prod.apk` (name
`*-debug-prod.apk`). Do not substitute the plain `mote-debug.apk` for a device that
already has the production-signed app.

Pair and connect the device before running the script. The script calls
`adb connect` but then waits indefinitely for the device, so confirm that
`adb devices -l` lists it as `device` first. A new pairing code and port are
required whenever the wireless debugging pairing dialog is reopened:

```sh
adb pair 192.168.0.8:<pairing-port> <pairing-code>
adb connect 192.168.0.8:<connect-port>
adb devices -l
```
