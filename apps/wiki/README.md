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
  snapshot/store, workspace/index, snippet conversion, export, provider loop.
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
# if this replaces an earlier Wiki registration, add `--replace` to connect-approve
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

`connect` registers all three Wiki Interpreter providers (`wiki/backlinks`,
`wiki/outline`, `wiki/transclude`) through one connection request. Use
`--provider-name NAME` to register only one, or `--no-provider` to connect as a
consumer only. The device keeps one attach loop per registered provider.
