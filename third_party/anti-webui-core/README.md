# anti-webui-core (vendored)

Copy of `anti-webui-core` 0.1.0 from
`https://github.com/bea4dev/AntiWebUI` at rev
`6908e3119db4ecf7080f57de59870e083f2cbc98` (MIT OR Apache-2.0).

Changes from upstream:

- Pointer events (`event.rs`, `ui.rs`): `PointerEvent::prevent_default` and
  `prevent_drag` let a pointer-down listener claim a press before focus or
  caret placement. `PointerKind::Down` is dispatched to listeners first; a
  claimed press skips focus and starts an `EditorPending` drag that places the
  caret only after 4 logical pixels of movement (so activating a link does not
  reflow the line). Focus changes applied during pointer-down ensure layout
  first, pending focus is applied after `report_resized` and forces redraw, and
  scrollbar hit testing ignores transparent scrollbars.
- Layout and painting (`tree.rs`, `layout.rs`, `paint.rs`, `view.rs`,
  `text/mod.rs`, `text/rich.rs`, `text/edit.rs`): `after_layout` registers
  one-shot callbacks that run after the next layout pass, and reposition runs
  even when style or layout changed. Carets use the glyph content extent
  instead of the full line box. `LineLook`/`RowLink` support a hanging indent
  for wrapped lines, and `TextLayout` re-breaks when it or the alignment width
  changes. `break_words` enables arbitrary word breaking
  (`OverflowWrap::Anywhere` + `WordBreak::BreakAll`) for text, rich text,
  `TextInput` and editors. Dashed underlines are supported through
  `LineLook::dashed`, `SpanData::dashed_underline` and painter runs of 2
  logical pixels on and 3 off at 65% opacity.
- Text editing (`text/editor.rs`, `view.rs`): caret offsets selected or followed
  by replace/undo are floored to grapheme cluster boundaries, so a caret mapped
  from another view never lands inside a combining or emoji sequence.
  `EditorRef::replace_and_select_without_scroll` edits data away from the caret
  without moving or scrolling it. Word motion and deletion use
  Neovim-style classes (whitespace, symbols, alphanumerics, hiragana, katakana,
  kanji; `々` is kanji and `ー` joins adjacent kana) instead of parley's word
  boundaries. Indentation uses two spaces per level. Programmatic selection
  changes request a caret scroll so off-screen find matches are revealed.
  `EditorRef` also exposes `undo`, `redo`, `reveal_line`,
  `caret_logical_rect`, `caret_on_first_visual_line` and
  `caret_on_last_visual_line`; `reveal_line` scrolls a row into view even when
  its row node does not exist yet.
- `Cargo.toml`: flattened from workspace inheritance into a standalone
  manifest. Dependencies are pinned to the same versions as the workspace, and
  `anti-webui-style` points at the same upstream rev.
- Upstream tests are not vendored; tests added by the changes above live in
  `#[cfg(test)]` modules inside `src`.
