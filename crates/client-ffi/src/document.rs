//! Block model over JNI: the Kotlin SDK receives the same structure the GUI
//! uses, with offsets converted to UTF-16 code units (Kotlin string indices).
//!
//! The wire form is the usual `{"ok": true, ...}` envelope; a malformed `!`
//! fence returns `{"ok": false, "error": {"code": "parse_error", ...}}`.

use harmion_wiki_core::{Alignment, Block, BlockKind, Document, Embed, ListMarker, TableRow};
use serde_json::{Value, json};

/// Parse a wiki body and return the SDK envelope.
pub fn parse_document(body: &str) -> String {
    match harmion_wiki_core::parse_document(body) {
        Ok(document) => crate::api::ok(document_json(body, &document)),
        Err(error) => crate::api::error_reply("parse_error", error.to_string()),
    }
}

fn document_json(body: &str, document: &Document) -> Value {
    let mut cursor = Utf16Cursor::new(body);
    let blocks = document
        .blocks
        .iter()
        .map(|block| block_json(&mut cursor, block))
        .collect::<Vec<_>>();
    json!({ "blocks": blocks })
}

fn block_json(cursor: &mut Utf16Cursor<'_>, block: &Block) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("start".into(), json!(cursor.at(block.start)));
    object.insert("startLine".into(), json!(block.start_line));

    match &block.kind {
        BlockKind::Heading { level, text } => {
            object.insert("kind".into(), json!("heading"));
            object.insert("level".into(), json!(level));
            object.insert("text".into(), json!(text));
        }
        BlockKind::Paragraph { text } => {
            object.insert("kind".into(), json!("paragraph"));
            object.insert("text".into(), json!(text));
        }
        BlockKind::Quote { text } => {
            object.insert("kind".into(), json!("quote"));
            object.insert("text".into(), json!(text));
        }
        BlockKind::Bullet {
            marker,
            indent,
            depth,
            text,
        } => {
            object.insert("kind".into(), json!("bullet"));
            object.insert("marker".into(), marker_json(marker));
            object.insert("indent".into(), json!(indent));
            object.insert("depth".into(), json!(depth));
            object.insert("text".into(), json!(text));
        }
        BlockKind::Code(code) => {
            object.insert("kind".into(), json!("code"));
            object.insert("info".into(), json!(&code.info));
            object.insert("language".into(), json!(&code.language));
            object.insert("text".into(), json!(&code.text));
            object.insert("closed".into(), json!(code.closed));
        }
        BlockKind::Table(table) => {
            object.insert("kind".into(), json!("table"));
            object.insert(
                "align".into(),
                json!(
                    table
                        .align
                        .iter()
                        .map(alignment_name)
                        .collect::<Vec<&str>>()
                ),
            );
            let rows = table
                .rows
                .iter()
                .map(|row| row_json(cursor, row))
                .collect::<Vec<_>>();
            object.insert("rows".into(), json!(rows));
        }
        BlockKind::Embed(embed) => {
            object.insert("kind".into(), json!("embed"));
            embed_json(&mut object, embed);
        }
    }

    // Table cells sit between the block start and end, so `end` comes last to
    // keep the UTF-16 cursor moving forward.
    object.insert("end".into(), json!(cursor.at(block.end)));
    object.insert("endLine".into(), json!(block.end_line));
    Value::Object(object)
}

fn embed_json(object: &mut serde_json::Map<String, Value>, embed: &Embed) {
    match embed {
        Embed::Page(target) => {
            object.insert("embed".into(), json!("page"));
            object.insert("raw".into(), json!(&target.raw));
            object.insert("id".into(), json!(&target.id));
            object.insert("title".into(), json!(&target.title));
            object.insert("fragment".into(), json!(&target.fragment));
            object.insert("label".into(), json!(&target.label));
        }
        Embed::Fence { spec, body, closed } => {
            object.insert("embed".into(), json!("fence"));
            object.insert(
                "spec".into(),
                json!({
                    "preset": &spec.preset,
                    "language": &spec.language,
                    "kinds": &spec.kinds,
                    "id": &spec.id,
                }),
            );
            object.insert("body".into(), json!(body));
            object.insert("closed".into(), json!(closed));
        }
        Embed::Query { text } => {
            object.insert("embed".into(), json!("query"));
            object.insert("text".into(), json!(text));
        }
        Embed::Interpreter { provider, args } => {
            object.insert("embed".into(), json!("interpreter"));
            object.insert("provider".into(), json!(provider));
            object.insert("args".into(), json!(args));
        }
    }
}

fn marker_json(marker: &ListMarker) -> Value {
    match marker {
        ListMarker::Bullet(ch) => json!({"type": "bullet", "char": ch.to_string()}),
        ListMarker::Ordered { number, delimiter } => json!({
            "type": "ordered",
            "number": number,
            "delimiter": delimiter.to_string(),
        }),
    }
}

fn row_json(cursor: &mut Utf16Cursor<'_>, row: &TableRow) -> Value {
    let cells = row
        .cells
        .iter()
        .map(|cell| {
            let start = cursor.at(cell.start);
            let end = cursor.at(cell.end);
            debug_assert!(start <= end, "cell span is inverted: {start}..{end}");
            json!({"text": &cell.text, "start": start, "end": end})
        })
        .collect::<Vec<_>>();
    json!({"line": row.line, "cells": cells})
}

fn alignment_name(alignment: &Alignment) -> &'static str {
    match alignment {
        Alignment::None => "none",
        Alignment::Left => "left",
        Alignment::Center => "center",
        Alignment::Right => "right",
    }
}

/// Converts byte offsets to UTF-16 code-unit offsets in one forward pass.
/// Callers pass offsets in non-decreasing order (blocks and cells are emitted
/// in source order).
struct Utf16Cursor<'a> {
    body: &'a str,
    byte: usize,
    utf16: usize,
}

impl<'a> Utf16Cursor<'a> {
    fn new(body: &'a str) -> Self {
        Self {
            body,
            byte: 0,
            utf16: 0,
        }
    }

    fn at(&mut self, offset: usize) -> usize {
        let target = offset.min(self.body.len());
        if target < self.byte {
            // Blocks are emitted in source order, so this only happens if the
            // serialization order changes. Recount instead of returning a stale
            // value.
            self.byte = 0;
            self.utf16 = 0;
        }
        while self.byte < target {
            let ch = self.body[self.byte..]
                .chars()
                .next()
                .expect("offset is a char boundary");
            self.byte += ch.len_utf8();
            self.utf16 += ch.len_utf16();
        }
        self.utf16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(body: &str) -> Value {
        serde_json::from_str(&parse_document(body)).expect("valid json")
    }

    #[test]
    fn offsets_are_utf16_code_units() {
        let json = parsed("# あ\n\n😀\n");
        assert_eq!(json["ok"], true);
        let blocks = json["blocks"].as_array().expect("blocks");
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["kind"], "heading");
        assert_eq!(blocks[0]["start"], 0);
        assert_eq!(blocks[0]["end"], 4);
        assert_eq!(blocks[0]["level"], 1);
        assert_eq!(blocks[0]["text"], "あ");
        assert_eq!(blocks[1]["kind"], "paragraph");
        assert_eq!(blocks[1]["start"], 5);
        assert_eq!(blocks[1]["end"], 8);
        assert_eq!(blocks[1]["text"], "😀");
        assert_eq!(blocks[1]["startLine"], 3);
    }

    #[test]
    fn table_cells_use_utf16_spans() {
        let json = parsed("| あ | 😀 |\n|---|---|\n| 1 | 2 |\n");
        let table = &json["blocks"][0];
        assert_eq!(table["kind"], "table");
        assert_eq!(table["rows"][0]["cells"][0]["text"], "あ");
        assert_eq!(table["rows"][0]["cells"][0]["start"], 2);
        assert_eq!(table["rows"][0]["cells"][0]["end"], 3);
        assert_eq!(table["rows"][0]["cells"][1]["text"], "😀");
        assert_eq!(table["rows"][0]["cells"][1]["start"], 6);
        assert_eq!(table["rows"][0]["cells"][1]["end"], 8);
    }

    #[test]
    fn embeds_and_lists_keep_their_shape() {
        let json = parsed("- a\n![[id:abc|Title]]\n");
        assert_eq!(json["blocks"][0]["kind"], "bullet");
        assert_eq!(json["blocks"][0]["marker"]["type"], "bullet");
        assert_eq!(json["blocks"][0]["marker"]["char"], "-");
        assert_eq!(json["blocks"][0]["depth"], 0);
        assert_eq!(json["blocks"][1]["kind"], "embed");
        assert_eq!(json["blocks"][1]["embed"], "page");
        assert_eq!(json["blocks"][1]["id"], "abc");
        assert_eq!(json["blocks"][1]["label"], "Title");
        assert_eq!(json["blocks"][1]["title"], Value::Null);
    }

    #[test]
    fn cursor_counts_utf16_and_handles_backwards_offsets() {
        let mut cursor = Utf16Cursor::new("あ😀x");
        assert_eq!(cursor.at(3), 1);
        assert_eq!(cursor.at(7), 3);
        assert_eq!(cursor.at(8), 4);
        // A caller that hands offsets out of order still gets the true count.
        assert_eq!(cursor.at(0), 0);
        assert_eq!(cursor.at(7), 3);
    }

    #[test]
    fn every_cell_span_matches_its_text() {
        for body in [
            "| a | b |\n|---|---|\n| 1 | 2 |\n",
            "| |   | b |\n|---|---|---|\n| || |\n",
            "| あ | 😀 |\n|---|---|\n| | 2 |\n",
        ] {
            let json = parsed(body);
            let blocks = json["blocks"].as_array().expect("blocks");
            for block in blocks {
                for row in block["rows"].as_array().into_iter().flatten() {
                    for cell in row["cells"].as_array().into_iter().flatten() {
                        let start = cell["start"].as_u64().expect("start");
                        let end = cell["end"].as_u64().expect("end");
                        let text = cell["text"].as_str().expect("text");
                        assert!(start <= end, "{body:?}: {start}..{end}");
                        assert_eq!(
                            end - start,
                            text.encode_utf16().count() as u64,
                            "{body:?}: {cell}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn contract_fixture_matches_the_serializer() {
        const BODY: &str = r#"# あ

😀

> q

- b
1. o

```rust
x
```

| a | 😀 |
|---|---|
| | 2 |

!```hledger
x
```

![[id:abc|L]]

!{{ q }}

![p/q(x)]
"#;
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../android/sdk/src/test/resources/document-contract.json"
        ))
        .expect("fixture is json");
        assert_eq!(fixture["body"].as_str(), Some(BODY));
        let expected = &fixture["expected"];
        let actual: Value = serde_json::from_str(&parse_document(BODY)).expect("json");
        assert_eq!(&actual, expected);
    }

    #[test]
    fn parse_errors_are_reported() {
        let json = parsed("!```bad id||x\n```\n");
        assert_eq!(json["ok"], false);
        assert_eq!(json["error"]["code"], "parse_error");
    }
}
