# anti-webui-core (vendored)

Copy of `anti-webui-core` 0.1.0 from
`https://github.com/bea4dev/AntiWebUI` at rev
`6908e3119db4ecf7080f57de59870e083f2cbc98` (MIT OR Apache-2.0).

Only change: caret offsets are floored to grapheme cluster boundaries
(`EditorData::clamp` and the selection follow after `replace`/undo), so a caret
mapped from another view never lands inside a combining sequence or an emoji
sequence. The dependency on `anti-webui-style` points at the same git rev as the
rest of the workspace.
