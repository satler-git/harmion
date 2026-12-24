# notes-import

One-off migration CLI for moving Obsidian vaults and Scrapbox (Cosense) exports
into a stopped Harmion node.

It opens the stopped node under its directory lock and writes directly as the
owner principal (no `admin.secret`), refusing to overwrite existing Content.
Content IDs are deterministic per source and relative path, so running the same
source twice skips what is already there.

```sh
nix develop --command cargo run -p harmion-notes-import -- \
  --node main --manifest sources.json --dry-run
```

A dry run still opens and locks the node database, so stop the daemon first
(`systemctl --user stop harmion@main.service`) or point `--node` at a restored
snapshot.

## Manifest

```json
{
  "sources": [
    { "kind": "obsidian", "name": "zk", "path": "/home/me/ws/zk" },
    { "kind": "obsidian", "name": "neozk", "path": "/home/me/ws/neozk" },
    { "kind": "cosense", "name": "satler", "path": "/home/me/ws/satler.json" },
    { "kind": "cosense", "name": "satler-p", "path": "/home/me/ws/satler-p.json" }
  ]
}
```

- Relative paths are resolved against the manifest directory.
- `--source zk` imports only that source. Selecting any Cosense source always
  imports every Cosense source in the manifest, because cross-project links
  need all page maps.
- A Cosense source `name` must equal the export's `name`.

## Conversion

Obsidian:

- `.obsidian`, `.trash`, `Templates`, `tpl` are skipped.
- The page title is the file stem. Frontmatter is removed from the body.
- `aliases` becomes `wiki.aliases`, `tags` becomes `wiki.tags`, and every other
  key becomes `user.<key>` (whitespace and other invalid key characters become
  `-`).
- Daily/weekly/monthly/yearly notes under `Daily/` or `Periodic/` get
  `wiki.period` and `wiki.date`. Weekly and monthly titles are normalized to
  `YYYY-Www` and `YYYY-MM`; the original stem is added as an alias.
- Image embeds and `localCover` files are registered as `attachment` Content
  whose original bytes live in the node's CAS. Only referenced images are
  imported. Non-image embeds stay as written and are reported.
- Links resolve only within the same vault. A unique title or alias becomes
  `[[id:<hex>|label]]`; same-page `[[#heading]]` becomes the current page's ID.
  Ambiguous or missing targets stay as `[[title]]` and are listed in the report.

Scrapbox:

- The first line is dropped when it repeats the page title.
- Each project is a separate namespace: a bare `[page]` resolves inside its own
  project, and `[/project/page]` resolves against that project when it is part
  of the import. External projects become `https://scrapbox.io/...` links.
- `[title]` becomes `[[title]]`, `#tag` becomes `[[tag]]`, and `[label URL]` or
  `[URL label]` becomes `[label](URL)`.
- `code:` becomes a fenced code block, `table:` becomes a Markdown table, and
  indentation becomes nested lists.
- `[* text]`, `[** text]`, `[*** text]`, `[> text]`, `[- text]`, `[/ text]`,
  `[$ text]`, and `.icon` are converted.
- Date-titled pages get `wiki.period=daily` and `wiki.date`.

## Report

`--json` prints the complete report. Without it, a human summary goes to
stdout and warnings/failures go to stderr. The report lists per-source page and
image counts, periodic-note counts, resolved/ambiguous/unresolved links,
unresolved link targets, warnings, and failures.

Exit code is 1 when any page or image failed. Successful writes are not rolled
back.

## Limits

- The node must be stopped; the tool takes the node lock.
- A page over the node's 1 MiB record limit fails and is reported.
- An image over 10 MiB is skipped and reported.
- Existing Content with the same deterministic ID is skipped only when its
  body, kinds, and requested attributes match; otherwise it fails.
- This is a migration tool, not a general import API. It does not update
  existing Content and does not resolve links across Obsidian vaults.
