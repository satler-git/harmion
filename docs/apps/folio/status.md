# Folio implementation status

Last updated: 2026-11-29

## Design

The v5 mockup ([HTML](../../assets/source/wiki-ui-design.html) / [PNG](../../assets/wiki/wiki-ui-design.png)) is superseded by
the refreshed shell and reading surface in [Folio GUI refresh](design.md). The
refresh keeps the feature set but changes the visual system and layout: serif display
type, a content-first reading block (article + 目次 rail), a separate on-demand
ページ情報 inspector, and an explicit 2-hop shelf. Screenshots: [home](../../assets/wiki/wiki-gui-home.png),
[search](../../assets/wiki/wiki-gui-search.png), [shelf](../../assets/wiki/wiki-gui-shelf.png),
[inspector](../../assets/wiki/wiki-gui-info.png), [outline](../../assets/wiki/wiki-gui-outline.png),
[shortcuts](../../assets/wiki/wiki-gui-shortcuts.png), [Markdown](../../assets/wiki/wiki-gui-markdown.png),
[empty](../../assets/wiki/wiki-gui-empty.png), [1440 with properties](../../assets/wiki/wiki-gui-1440-info.png).

- Reading block: library 264 + `article (max 800) + 目次 (176)` centred as a unit;
  the rail hides when the remaining block would be narrower than 900 px, then `Ctrl+3`
  opens a standalone 目次 panel
- Inspector is a 360 px on-demand column (Ctrl+I), hidden by default; it has only
  `リンク` / `ページ情報`, so 目次 and properties never share a segmented control
- 2-hop shelf is click/`Ctrl+Alt+L`, not hover; only its 36 px handle is visible
- Tabs, backlink footer, rich inline Markdown, copyable code blocks
- Ctrl shortcuts: `Ctrl+K` search, `Ctrl+E` Neovide, `Ctrl+I` info,
  `Ctrl+N` new, `Ctrl+P` quick open, `Ctrl+W` close tab, `Ctrl+[`/`Ctrl+]`
  history, `Ctrl+1`/`Ctrl+2`/`Ctrl+3` inspector mode, `Ctrl+\` sidebar,
  `Ctrl+Alt+L` 2-hop shelf, `?` shortcut sheet
- Code snippets must be syntax highlighted (FR-55)

## Framework decision

Stay on the pinned AntiWebUI revision. The audit found no framework capability that
blocks the Folio UI; the visible gaps were app code (hand-written Markdown, no link
routing, always-open inspector) or unused APIs (`markdown`, SVG images, popups). See [the refresh document](design.md#framework-decision) for the
comparison and the maintenance caveat (git-only pin, single maintainer).

## Implemented and verified

### `crates/wiki-core`

- `!` fence parsing, preset/language/kinds, canonical `preset|kinds||id`
- `[[target|label]]`, `![[target]]`, `![provider(args)]`
- Markdown outline extraction, code-fence masking
- Link index: outgoing, backlinks, 2-hop suggestions
- 19 unit tests pass

### `apps/wiki-server`

- Local-first Unix-socket JSON-RPC; existing `list/open/workspace/search/save`
- Atomic JSON persistence (`serve --data PATH`, 0600), in-memory fixtures by default
- `status`, `create_page`, `create_snippet`, `convert_fence`, `delete`,
  `transclude`, `export`, `conflicts`
- `workspace` returns page, before/after, snippet, outline, links,
  related snippets, recent, page info
- `save --auto-convert` creates snippets for loose `!` fences and canonicalizes
  the host; the Neovim plugin rewrites the buffer after conversion
- `provider_list`/`provider_call` implement local `wiki/backlinks`,
  `wiki/outline` and `wiki/transclude`; platform registration is separate
- Dev-only `--node DIR` snapshot using `harmion-client::Client::from_directory`
  (admin secret). `save` is body-only and refuses if the node body changed since
  the snapshot; create/convert/delete still return 501.
- 64 + 3 tests pass (unit + socket integration); client 7

### `apps/wiki-lsp`

- stdio LSP; `wiki://<id>` virtual documents; Content-Length framing
- diagnostics, definition, references, completion, hover
- Server unavailable still yields local diagnostics
- Unit tests pass; live probe against `wiki-server` confirmed initialize,
  diagnostics, definition to `wiki://p-goals`, references, completion
- No write path and no credentials/tokens

### `apps/folio/nvim`

- `:WikiOpen`, `:WikiNew`, `:WikiSave`, `:WikiList`, `:WikiSearch`,
  `:WikiWorkspace`, `:WikiTitle`, `:WikiTags`, `:WikiDelete`, `:WikiLspStart`
- `wiki://<id>` buffers, `BufWriteCmd`, 1.5s debounced autosave,
  swap-file recovery, LSP auto-start
- Headless tests cover open/save, auto-convert, new page, autosave, metadata
  and delete

## GUI

- Refreshed shell is implemented in AntiWebUI: pinned library header, a centred reading
  block (`article ≤800 + 目次 176`), a separate on-demand ページ情報 inspector, explicit
  2-hop shelf, palette, shortcut cheat sheet and the Neovide manager.
- 目次 and ページ情報 are independent surfaces. Ctrl+3 collapses/restores the rail when it
  fits, or opens a floating 目次 panel when it does not; Esc closes the topmost layer.
- A wiki with no pages gets a real welcome state with retry/create guidance; fixtures are
  snapshot-only, and the status bar no longer labels an empty wiki as a built-in sample.
- Tab clicks and links to already-open pages switch the article; each tab keeps its own
  scroll offset and active heading (persisted across launches), `Ctrl+Tab` cycles tabs with
  a focus ring, and Space/PageUp/PageDown scroll the article without a pointer.
- Search highlights matched text in titles and excerpts. The editor watcher polls the
  active page revision every 2s while Neovide is attached and refreshes the article in
  place without losing the scroll position. Outline clicks land the
  heading below the top edge and scrolling updates the active outline entry. Outline and
  fragment navigation also send `WikiGoTo` to Neovim, so the editor buffer and cursor
  follow the GUI (one-way; see the gaps).
- Reading surface: IBM Plex Sans JP + Noto Serif CJK JP, 800 px article,
  inline bold/italic/strike/code/links, clickable `[[wiki links]]`, backlinks
  footer, code copy button, quieter tables/quotes.
- Material Symbols Outlined icons (one subset font per used glyph), tooltips
  with shortcuts, and right-click menus on tabs, page/snippet rows, links,
  2-hop rows and the article. Copy actions show a toast.
- Prose, lists, tables and quotes go through `markdown_view`; headings, code, embeds,
  transclusions and interpreters stay app-rendered so outline anchors and the code copy
  button survive. Fenced code is coloured by `anti-webui-code` (tree-sitter, 14
  languages); ledger/hledger keeps the app-specific highlighter.
- `?` opens a shortcut cheat sheet; `Ctrl+\` toggles the library and `Ctrl+3` toggles the
  目次 rail/panel. Tooltips carry the chords of icon-only controls.
- The property panel shows aliases, a clickable backlink count opens links, and the
  article header/footer expose backlinks instead of hiding them.
- Offscreen snapshots are documented with `--snapshot`, `--search`, `--shelf`,
  `--info`, `--outline`, `--shortcuts`, `--empty`, `--tab`, `--page`, `--width` and
  `--height`; the 1600x1000 and 1280x800 layouts were both rendered.
- New page is wired through `create_page` and `Ctrl+N`; suggestions choose
  distinct via groups.
- `cargo test -p harmion-wiki-gui` (8 passed, 1 ignored) and
  `cargo clippy -p harmion-wiki-gui --all-targets --no-deps -- -D warnings`
  pass.

## Implemented against a real node

- The `--node` adapter performs real create/edit/convert/delete with a body-diff
  guard; integrated connect, refresh-token rotation and the 0600 credential
  store are implemented.
- SQLite FTS5/trigram search with NFKC normalization and tag queries; the export
  tree can be re-imported without duplicate Content.
- GUI keeps a 0600 offline cache, long-polls the `watch` endpoint, reconnects,
  and supports revision-checked delete and a Neovim conflict diff.
- Interpreter streaming v1 is implemented: >64 items, chunked input, 128 MiB
  explicit limit, cancellation and tests.

## Platform gaps / honest limits

- Reads are still a startup snapshot. The GUI long-polls `watch` (20s), applies
  updates on the UI thread, reconnects, and keeps an offline cache of
  summaries/workspaces. A WebSocket push path is not used.
- **Bulk `import` is not wired to the node backend**: `import` is outside the
  node write allowlist (`apps/wiki-server/src/store.rs`), so importing an
  existing Scrapbox/Obsidian export into a node-backed wiki returns 501. Use the
  JSON backend, or extend the allowlist.
- **No app-level kind/delete conflict resolution**; those are owner/admin only.
- No atomic host+snippet save; fence conversion is two saves and reports partial
  failure.
- Interpreter output streaming remains out of scope.
- Git commit signing may be skipped when the GPG passphrase is unavailable.

## Remaining app gaps

- Updates use a 20s long-poll `watch`; there is no WebSocket push or resume
  backfill across a node restart.
- Conflict merge is a 2-way diff; no common-ancestor 3-way merge.

- Cache/subscription follow-up, offline snapshot and permission-loss handling (FR-19, FR-23).
- Conflict candidates/manual merge UI (FR-25) and deletion confirmation (FR-26).
- Import, block references, snapshots and layout presets (FR-29, FR-31, FR-35, FR-52).
- 10k-page FTS5 performance and Japanese 2-character search (FR-21).
- Provider uniqueness/replacement and registration approval (FR-43, FR-44).
- GUI: keyboard focus rings on rows/tabs, local image/SVG embeds, AccessKit/AT-SPI.
- Markdown segmentation is line-based: setext headings and fences nested in lists render
  but do not reach the outline. A block scanner or the upstream heading-anchor API is the
  next correctness step.
- The watch loop flips the source to offline when the server connection drops, instead of
  claiming a live connection while calls fail.
- Neovim position sync is one-way: the GUI calls `:WikiGoTo <id> <line>` when the outline or
  a fragment link is used. Neovim -> GUI scroll reporting still needs an `editor_state` RPC
  and must yield to edits and conflicts.
- Visual pass still owed for tab shape/overflow and the three-column 2-hop shelf.

## Next

1. Wire the full OAuth connect/refresh path and real-node save/conflict tests.
2. Add subscription catch-up and the offline cache.
3. Add the streaming interpreter contract and provider registration.
4. Fill the app gaps above, starting with transclusion rendering and conflicts.

## Conflict and delete flow

`save`, `update_meta` and `delete` are revision-checked. A stale save keeps the
buffer dirty and records the current server body; `:WikiConflict` opens a
side-by-side diff for manual merge. The GUI delete action requires a second
click and sends the displayed revision. This is a 2-way manual flow, not a
3-way merge against a common ancestor.

## Functional UI evidence

The GUI is no longer a static mock: the sidebar lists every page, tag chips
filter pages/snippets, search uses the server, tabs load workspaces, outline
entries scroll the article, links/2-hop rows open Content, new/rename/tags/
delete/conflict routes call the server, and Markdown headings/lists/tables/
quotes/code plus embeds/transclusions/interpreter panels are rendered from
Content data. [Home](../../assets/wiki/wiki-gui-home.png), [search](../../assets/wiki/wiki-gui-search.png),
[shelf](../../assets/wiki/wiki-gui-shelf.png), [inspector](../../assets/wiki/wiki-gui-info.png) and
[Markdown](../../assets/wiki/wiki-gui-markdown.png) snapshots show the refreshed shell.

`target/debug/wiki-gui --page "Markdown 見本" --snapshot out.png` opens a page
directly; the GUI polls every 2s, reconnects, and falls back to the 0600
offline cache with an `オフラインキャッシュ` label. Add `--info` or `--shelf`
to capture the drawer and shelf states, and `--width/--height` for a
non-default viewport.

## UI/editor pass

The GUI is split into `ui`, `toolbar`, `shelf`, and `palette` modules plus the
existing `neovide`/`highlight` modules. Tabs only switch views; opening Neovide
is explicit (`Ctrl+E` or the Neovide control), so browsing no longer focuses or
launches the editor. Sidebar All/Recent modes, sidebar collapse, centered
search with arrow-key selection, 2-hop keyboard selection, aligned 30 px
toolbar controls, larger hit targets, pointer cursors, and an explicit shelf
close control were added.

Neovim receives absolute `WIKI_SERVER_CMD`, `WIKI_LSP_CMD`, `WIKI_SOCKET`, and
the dedicated server socket. The plugin honors those env values, sets
`titlestring = "Harmion Folio — <title>"`, and the GUI focuses that titled
Neovide window only after an explicit edit request.

## Field conflict candidates

`save` and `update_meta` conflicts now record transient field candidates:
body/title/tags/aliases with `current`, `provided`, and both revisions. The
`conflicts` RPC returns them; Neovim's `:WikiConflict` shows the body diff and
names the conflicting fields, and `:WikiResolve` saves the manually merged
buffer with the current revision. This is still a 2-way merge (no common
ancestor) and the candidates are intentionally not persisted across restart.

## Known issues in the Android app (2026-11-29)

- A save whose `view` is `null` (response too large, not deletion) is reported
  as 削除されました.
- Conflict resolution lives in the node app (C-11); the Folio app only labels
  the conflict and has no entry point to that screen yet.
- The shared document renderer (used for embedded pages) renders the model:
  tables (inline links and `\|`), code and embeds render as widgets. The
  top-level page opens directly in the editor; there is no reading view or edit
  button. Related and backlinks follow the body. `#section` embeds show only
  that section; `#^block` references show ブロック参照は未対応. Unresolved id
  references show 参照不可: deleted, forbidden and out-of-subscription pages
  cannot be told apart until the node is probed (C-11).
- Embeds render with a cap: the ⋯ toggles 折りたたむ / 開く and offers
  ページで開く (including the depth-3 cap). A collapsed embed shows the first
  two lines plus 開く as local state, never written to the Content. A cap click
  opens the target page but does not scroll to its heading. The per-page
  expansion budget and block-level virtualization are not implemented; parsed
  pages are cached (16); the depth-2 in-place editing, the snippet header and
  the ⋯ 解除 action are pending.
- The inline live preview renders headings, bold, italic, inline code,
  links, list markers and quotes; the focused field's cursor line stays raw
  with tinted markers, while other lines and unfocused fields hide the
  markers (inactive bullets show ・, ordered items their number, quotes ▎).
  Intraword `_` and `*` surrounded by spaces stay literal; a composing IME
  line is drawn plain. The editor's Home moves to the source line start before
  a hidden heading and is consumed there, so a second Home does not jump past
  the markers; a selection collapses to the line start of its lower bound,
  while Shift/Ctrl Home keep Compose's behaviour. The visible content's tap
  maps to the character (not the marker). The whole cursor line is raw rather
  than only the marker under the caret; link tapping and the table/code fence
  cursor switch are not implemented. Enter continues a list (the indent and
  marker are inherited, ordered items increment, an empty item outdents; the
  settings switch can turn it off). Tab/Shift+Tab indents or outdents the
  selected lines and their deeper descendants; Backspace at a list line's
  start outdents one level (or removes the marker at the top). The bullet tap
  collapse, reordering (§19) and the §14 indent/outdent toolbar are not
  implemented.
  Nested emphasis, escapes, long-document performance and the deprecated
  VisualTransformation path remain. The rendering of the empty/second-line
  headings is covered by unit tests, but Home itself has no UI test, and
  real-device IME behaviour is still unverified.
- The editor keeps the whole body as one document and splits only at tables,
  embeds and code fences: text runs (headings, lists, quotes) are separate
  fields, code fences are monospace source-field widgets, tables open the cell
  editor, embeds render read-only. The line break before a widget belongs to the
  widget and empty text runs exist above/below leading and trailing widgets, so
  a widget cannot be joined to the preceding line.
  A table save reconciles field by field: a field whose text is unchanged keeps
  its cursor and selection; a field whose source changed takes the new text, so
  a table edit cannot leave stale text behind. There is no document-level undo.
  Table rows, columns and alignment can be edited in the table dialog (row and
  column adds are appended, deletes remove the last; the header stays). Cell
  edits use the cell-range write-back; empty padding added for ragged rows is
  ignored unless filled or its alignment changes. Structural/alignment edits
  rewrite the table with LF and no indentation. Code has a simple
  keyword/string/comment/number highlighter in the editor and embedded pages;
  focus-dependent code rendering, embed editing (depth 2), marker-level
  show/hide and conflict handling are not implemented. A new table/embed/
  code typed into a text run becomes a widget only after a table save or
  reopening the editor. Rotation discards an open table dialog's unsaved
  changes. The title is set at creation and is not editable yet.
- Page properties sit under the title: collapsed as `プロパティ N` (hidden when
  none), expanded into key/value rows. `user.*` can be added, edited and
  removed from the section or the page menu (⋯); the save carries the current
  draft body and the attribute. `wiki.template` / `wiki.date` are read-only and
  other apps' attributes stay hidden. Values are strings only (no type switch or
  key completion); the property dialog has no UI test, and scripted entry in the
  headless emulator is unreliable because the IME pans the dialog. Dailies used
  to write `wiki.wiki.template` / `wiki.wiki.date` (double namespace); those
  legacy attributes are not shown, while new dailies write `template` / `date`
  in the wiki namespace.
- Typing `[[` opens a completion above the IME: page titles (prefix first,
  empty/template tags) and 『X』を作る when no exact title exists; tapping one
  inserts `[[Title]]` and keeps the cursor after the brackets. Selecting text
  shows 太字 / リンク / 見出し, which wrap the selection or toggle the heading
  marker. The completion bar sits at the bottom rather than beside the caret,
  offers `[[` only (not `![[` / `!{{`), and has no keyboard navigation. A
  long-press in the emulator shows the platform's selection menu, so the
  custom bar is unit-tested but not visually confirmed there.
- An external change stops autosave, the completion save and link-navigation's
  save, and the back is held until the banner's 読み直す / 上書き is chosen. A
  save is applied to the editor only when its ticket, page and edit epoch are
  still current; a completion that cannot apply returns false, so done and
  openSaving keep the page, and a stale save no longer clears the pending
  draft. The 410 token refresh compares the page's own base, re-checks the
  epoch after the get and before the resend, and updates the index only for a
  current page. A pending draft's page is watched by publish too, so a remote
  change advances the epoch and stops the replay; the retry applies to the
  closed page only while it is current. When the subscription no longer
  contains the open page, the editor closes to the home and the list shows
  削除されました (the draft is dropped; C-11). The echo test uses only the
  latest saved body: a remote reversion to any older body is detected, while a
  delayed echo of an older save can look like a remote change (the
  subscription view has no update id). Conflict resolution in the node app
  (C-11), a save the node accepted after a remote event had already arrived,
  the single pending-draft slot, and the lack of an update id remain open.

- ホームは最近と「今日のデイリー」を出し、アプリバーの虫眼鏡から検索する
  （タイトル一致→本文一致→空ページ、抜粋、空クエリは最近、完全一致が
  無ければ『X』を作る）。デイリーはタイトルが ISO 日付の普通のページで、
  設定で選んだ雛形から変数を置換して作り、`wiki.template=daily` /
  `wiki.date` を付ける。デイリーのセクション合成（literal/include/
  collection/computed）・前日/翌日移動・週次/月次は未実装。全文検索の索引は
  ノードの SQLite に FTS5 trigram で入った（本文と `wiki.title`、3文字以上は
  trigram、1〜2文字は部分一致、条件・読み取りフィルター・Content ID 順）。
  App API の `search` とアプリの接続はまだで、検索対象は購読範囲だけ。
  すべてのページは更新順（月見出し）/大きい順/孤立を選べるが、種別の印は
  雛形のタグだけ。ドロワーの「雛形から作る」はノードにある `template`
  ページを一覧するだけで、アプリ内で雛形を作る/印を付ける入口は無い。
  同期の状態は接続状態と再試行だけで、アカウントや端末の情報は出さない。
  設定はデイリーの雛形・本文の文字の大きさ（小/中/大）・箇条書きの自動継続・
  「Folio について」→ バージョンとライセンス（AboutLibraries の
  `LibrariesContainer` で Gradle 依存の全文、Rust のネイティブメタデータは
  `android/licenses` から収集）まで。自動継続の行はラベルごと切り替わる。
  文字の大きさは本文だけで、見出しの体裁・コード・関連行は固定。コードの
  折り返し・折りたたみの既定・索引の再構築・失敗した保存の再試行は未実装。
  起動は最後に開いたページを復帰し、戻るとホームに返る。
- 競合の残る経路: 古い保存の遅延エコーが遠隔更新に見える（購読ビューに
  更新 ID が無い）、ノードが遠隔更新後に受理した保存はアプリから取り消せ
  ない、pending draft は1スロットのみ。C-11 の解決 UI は未実装。

Implemented on 2026-11-29: the shared-model renderer for embedded pages,
section filtering, inline table cells, the table editor (cell write-back plus
row, column and alignment editing), the page back stack and the parse cache. A
page opens directly in the editor (no reading/edit button); related and
backlinks follow the body. The editor keeps text runs continuous and places
tables, embeds and code fences as widgets, with widget-owned separators and
editable empty runs at both ends. Inline Markdown renders while editing:
headings, bold, italic, inline code and link labels are drawn, the focused
field's cursor line stays raw with tinted markers, other lines render, the
offset mapping keeps the caret on the same source characters, and the line
start stays reachable through a hidden heading marker. Code has a simple
keyword/string/comment/number highlighter. Home lists the recently opened
pages (falling back to the latest pages) and reopens the last opened page at
launch; the drawer reaches すべてのページ (updated/links/orphans), 雛形から作る
(a template picker with `{title}`/`{today}`/`{yesterday}` substitution) and
同期の状態. Search opens from the home/all-pages app bar and matches the
subscribed pages immediately: title matches, body matches with an excerpt,
empty pages last, and 『X』を作る when no exact title exists. Today's daily is
a page titled with the ISO date, created from the template chosen in settings
(with `wiki.template=daily` and `wiki.date`), and the settings row picks that
template.

Polished on 2026-11-29: an 11/12/15/30 type scale, section headings aligned
with the rows and marked as headings for accessibility, 15sp rows with 12sp
metadata, the editor title at 15sp semibold with error-colored save and
deletion notices, search match highlights (case-insensitive ranges), excerpts
that keep the body's case and drop block markers, the properties section
animating its expansion, IME padding on the dialogs, 24dp list bottom padding
and 16sp drawer items. The page rows still show no updated date: the node's
read view does not deliver `wiki.updated_at`, so `Page.updatedAt` stays 0 and
the monthly grouping falls back to a flat list. The drawer has no icons (§18
wants Material Symbols), the editor has no selection toolbar or `[[`
completion yet, and a failed save shows in the header rather than as a
snackbar (§10).

Fixed on 2026-11-29: `settings_version` (`%1$s`), text typed while `done()`'s
save was in flight, `[[id:<hex>|<label>]]` / `#fragment` link resolution, the
false 別の端末で更新されました shown after the app's own create/save echo, and
the review findings on the live preview: intraword `_`/spaced `*`, line-start
mapping, unfocused segments, IME composition, heading/inline style order, and
autosave over a remote change. The external check compares the incoming body
with the last saved body, delayed echoes of the app's own saves are ignored,
and the index is rebuilt after every save.
CI now runs `:folio:lintDebug` in addition to the unit tests and debug build.
