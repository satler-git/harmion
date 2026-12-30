# Wiki app

A local-first personal wiki on Harmion. The current shell and reading surface
are described in [docs/apps/folio/design.md](../../docs/apps/folio/design.md), which
supersedes the older [v5 mockup](../../docs/assets/source/wiki-ui-design.html); implementation
status and platform gaps are in
[docs/apps/folio/status.md](../../docs/apps/folio/status.md).

## Layout

- [`crates/wiki-core`](../../crates/wiki-core): wiki syntax, links,
  transclusion, outline, canonical fences, link index.
- [`apps/wiki-server`](../wiki-server): Unix-socket JSON-RPC, node-backed
  snapshot/store, workspace/index, snippet conversion, export, built-in
  Interpreter v2 providers and their single-WebSocket attach loop.
- [`apps/wiki-gui`](../wiki-gui): Folio shell (AntiWebUI).
- [`apps/wiki-lsp`](../wiki-lsp): stdio LSP for `wiki://<id>`.
- [`apps/wiki/nvim`](nvim): Neovim plugin and integration test.

## Run locally

```sh
nix develop
cargo build -p harmion-wiki-server -p harmion-wiki-gui -p harmion-wiki-lsp
./target/debug/wiki-server serve --socket target/wiki.sock --node ./node-a
WIKI_SOCKET=target/wiki.sock ./target/debug/wiki-gui
```

Without `--socket` or `WIKI_SOCKET`, the server and all clients use
`$XDG_RUNTIME_DIR/harmion/wiki.sock` (falling back to
`/tmp/harmion-wiki-m0.sock` when `XDG_RUNTIME_DIR` is unset).

`serve` requires `--node DIR`: production uses the Harmion node as the source
of truth. Search (`search` RPC and the GUI palette) uses the connected node's
Search API, so the GUI does not keep a separate search index. The local JSON
store, fixture startup and bulk import subcommand have been removed.

If the GUI cannot create a window, run it inside `nix develop`; the devShell
sets the Vulkan/EGL paths. The Folio shell starts by default.
`wiki-gui --snapshot PATH` renders offscreen, and `--page TITLE`, `--width N`
and `--height N` choose the page and viewport. `--line-look-proof` runs the
editor proof harness.

Neovim:

```sh
nvim --headless -u NONE -i NONE --listen target/nvim.sock \
  -c 'set rtp+='"$PWD"'/apps/wiki/nvim' \
  -c 'lua vim.g.wiki_socket=vim.fn.getcwd().."/target/wiki.sock"; vim.g.wiki_server_cmd={vim.fn.getcwd().."/target/debug/wiki-server"}; vim.g.wiki_lsp_cmd={vim.fn.getcwd().."/target/debug/wiki-lsp"}; vim.cmd("runtime! plugin/wiki.lua")'
```

See [apps/wiki/nvim/README.md](nvim/README.md).

## Local API

`wiki-server` speaks one JSON object per line over a Unix socket:

- `list`, `open`, `workspace`, `search`, `save`
- `status`, `create_page`, `create_snippet`, `convert_fence`, `delete`,
  `transclude`, `export`, `conflicts`, `provider_list`, `provider_call`,
  `attachment_put`, `attachment_get`, `attachment_gc`
- `interpreter-list`, `interpreter-describe`, `interpreter-watch`,
  `interpreter-call`, `interpreter-cancel` (the snake_case aliases are also
  accepted). These are local bridges to the node's Interpreter v2 App API and
  require `serve --node`; `interpreter-watch` long-polls for up to 20 seconds,
  and calls/cancels run on separate connections so a waiting call never blocks
  cancellation.

`provider_list` / `provider_call` remain as the local-only helpers for the
built-in providers and for older clients. Node-backed clients use the
Interpreter v2 bridge above.

CLI helpers: `list`, `open`, `workspace`, `search`, `save`, `status`,
`conflicts`, `transclude`, `export`.

## Node mode

`serve --node DIR` is required. It loads a snapshot of `kind=wiki` Contents and
reads the normal app credentials from `<node>/credentials.json` (mode 0600)
produced by `wiki-server connect --node DIR`. Body saves, page/snippet
creation, fence conversion, metadata updates, delete and attachments are wired
to the node: the server re-reads the node, refuses if the body changed since
the snapshot, and saves with a fresh edit token. `admin.secret` is not used
(it has been removed from the node). Subscribe/resume follow node changes
after the startup snapshot. What is still missing against a node:

- app-level kind/delete conflict resolution (owner/admin only),
- node attachment originals are image-only and GC only reports the referenced
  set (the node owns the originals).

See [docs/apps/folio/status.md](../../docs/apps/folio/status.md).

## Tests

```sh
cargo nextest run -p harmion-wiki-server -p harmion-wiki-lsp
# with `serve --node` on target/wiki-m0.sock (tests create their own Content):
nvim --headless -u NONE -i NONE -c 'luafile apps/wiki/nvim/test/m0.lua'
```

## Connect to a real node

The Wiki app uses the integrated connection flow and normal app credentials,
not `admin.secret`:

```sh
./target/debug/wiki-server connect --node ./node-a
# approve the printed connection_id in `harmion tui` (approval inbox) or with
# `harmion --node ./node-a connect approve CONNECTION_ID`
# if this replaces an earlier Wiki registration, add `--replace`; the CLI
# captures the current manifest digests unless --expected-manifest-digest
# NAME=DIGEST is given
./target/debug/wiki-server serve --node ./node-a
```

Tokens are stored in `<node>/credentials.json` with mode 0600 and refreshed
before expiry. Add every kind produced by a `!` fence to the write grant, e.g.
`--write-kind wiki,snippet,ledger,free`. Reads start from a startup snapshot;
subscribe/resume follow node changes.

For a desktop session, install and enable `harmion-wiki@main.service` as
described in [docs/ops/linux-service.md](../../docs/ops/linux-service.md).

The GUI writes a 0600 cache under the normal `~/.cache/harmion-wiki/`. If the
server is stopped, it opens that cache and labels the window
`オフラインキャッシュ` instead of silently showing demo data.

`connect` registers all three Wiki Interpreter providers (`wiki/links`,
`wiki/outline`, `wiki/transclude`) as `ProviderManifest` entries in one
version 3 connection offer, with a default `wiki/*` `provide_patterns` grant and
`*` `call_patterns`; use `--no-call` / `--no-provide` to omit those grants,
`--provide-name PATTERN` to choose provide patterns, `--provider-name NAME` to
register only one manifest, or `--no-provider` to connect without registering
manifests (the provide patterns are still granted for later dynamic
registration). `--no-provide` also suppresses the manifests. On approval, the
node returns `provider_id` bindings that are stored in `credentials.json`.

On startup `serve --node` registers the built-in manifests matching the app's
`provide_patterns`, rechecks `pending` ones with bounded backoff until the
owner approves them, and attaches every approved `(provider_id,
manifest_digest)` over one shared `/provider/v2/connect` WebSocket. Detached or
tombstoned names wait rather than tight-looping. The node, subscription pump and
provider loop share one process-wide `RefreshGate`; a reconnecting provider
reloads `credentials.json` inside the gate and only refreshes when needed, so a
rotated refresh token is not presented twice.

The built-in manifests declare `reads: ["wiki"]`, `contract_version: 2` and
`max_concurrency: 8`; there is no `default_timeout_ms` (timeouts are per call).
All three validate their explicit `input` strictly against their manifest
schema; unknown keys, wrong types and out-of-range values are rejected instead
of being ignored or clamped.

- `wiki/links` takes `id`, optional `include` (any of `outgoing`, `backlinks`,
  `two_hop`; default all) and optional `limit` (1..=200, default 50). It returns
  the requested sections as `data` plus a Markdown display. A section capped by
  `limit` sets `truncated` and the whole call returns `partial: true`. Ordering
  is deterministic and independent of timestamps: `outgoing` by target key,
  `backlinks` by title then Content ID, and `two_hop` by descending weight then
  via key, target title and target key.
- `wiki/outline` takes `id` and returns headings with line numbers.
- `wiki/transclude` takes `id` and optional `depth` (1..=3, default 1).

The local bridge exposes the node's `displays[]` result; `wiki-gui` consumes
that result through `interpreter-list` / `interpreter-watch` /
`interpreter-call` instead of calling node internals. The Folio GUI parses
`![provider(args)]` with a generic argument parser: empty args, a JSON object,
or comma-separated `key: value` pairs whose values are JSON literals or bare
identifiers (including array elements such as `include: [backlinks, two_hop]`).
Malformed args show a quiet `invalid_input` error without sending an RPC, and
`id` is filled from the embedding page only when the args do not set it. On the
legacy local path the parsed `input` object is forwarded to `provider_call`
without dropping fields.
