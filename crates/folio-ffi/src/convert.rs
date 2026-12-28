use super::*;
use std::collections::BTreeMap;

pub(super) struct Utf16Offsets {
    byte_to_utf16: HashMap<usize, i32>,
    utf16_to_byte: BTreeMap<i32, usize>,
}

impl Utf16Offsets {
    pub(super) fn new(body: &str) -> Self {
        let mut byte_to_utf16 = HashMap::new();
        let mut utf16_to_byte = BTreeMap::new();
        let mut utf16 = 0i32;
        for (byte, character) in body.char_indices() {
            byte_to_utf16.insert(byte, utf16);
            utf16_to_byte.insert(utf16, byte);
            utf16 += character.len_utf16() as i32;
        }
        byte_to_utf16.insert(body.len(), utf16);
        utf16_to_byte.insert(utf16, body.len());
        Self {
            byte_to_utf16,
            utf16_to_byte,
        }
    }

    pub(super) fn at(&self, byte: usize) -> i32 {
        *self.byte_to_utf16.get(&byte).unwrap_or(&0)
    }

    pub(super) fn byte_at(&self, utf16: i32) -> usize {
        self.utf16_to_byte
            .range(..=utf16)
            .next_back()
            .map_or(0, |(_, byte)| *byte)
    }
}

pub(super) fn block_json(offsets: &Utf16Offsets, block: &core::Block) -> Block {
    let kind = match &block.kind {
        core::BlockKind::Heading { level, text } => BlockKind::Heading {
            level: i32::from(*level),
            text: text.clone(),
        },
        core::BlockKind::Paragraph { text } => BlockKind::Paragraph { text: text.clone() },
        core::BlockKind::Quote { text } => BlockKind::Quote { text: text.clone() },
        core::BlockKind::Bullet {
            marker,
            indent,
            depth,
            text,
        } => BlockKind::Bullet {
            marker: list_marker(marker),
            indent: *indent as i32,
            depth: *depth as i32,
            text: text.clone(),
        },
        core::BlockKind::Code(code) => BlockKind::Code {
            info: code.info.clone(),
            language: code.language.clone(),
            text: code.text.clone(),
            closed: code.closed,
        },
        core::BlockKind::Table(table) => BlockKind::Table {
            align: table.align.iter().copied().map(alignment).collect(),
            rows: table
                .rows
                .iter()
                .map(|row| TableRow {
                    line: row.line as i32,
                    cells: row
                        .cells
                        .iter()
                        .map(|cell| TableCell {
                            text: cell.text.clone(),
                            start: offsets.at(cell.start),
                            end: offsets.at(cell.end),
                        })
                        .collect(),
                })
                .collect(),
        },
        core::BlockKind::Embed(embed) => BlockKind::Embed {
            embed: embed_json(embed),
        },
    };
    Block {
        start: offsets.at(block.start),
        end: offsets.at(block.end),
        start_line: block.start_line as i32,
        end_line: block.end_line as i32,
        kind,
    }
}

pub(super) fn list_marker(marker: &core::ListMarker) -> ListMarker {
    match marker {
        core::ListMarker::Bullet(marker) => ListMarker::Bullet {
            marker: marker.to_string(),
        },
        core::ListMarker::Ordered { number, delimiter } => ListMarker::Ordered {
            number: *number as i64,
            delimiter: delimiter.to_string(),
        },
    }
}

pub(super) fn alignment(value: core::Alignment) -> Alignment {
    match value {
        core::Alignment::None => Alignment::None,
        core::Alignment::Left => Alignment::Left,
        core::Alignment::Center => Alignment::Center,
        core::Alignment::Right => Alignment::Right,
    }
}

pub(super) fn embed_json(embed: &core::Embed) -> Embed {
    match embed {
        core::Embed::Page(target) => Embed::Page {
            raw: target.raw.clone(),
            id: target.id.clone(),
            title: target.title.clone(),
            fragment: target.fragment.clone(),
            label: target.label.clone(),
        },
        core::Embed::Fence { spec, body, closed } => Embed::Fence {
            spec: FenceSpec {
                preset: spec.preset.clone(),
                language: spec.language.clone(),
                kinds: spec.kinds.clone(),
                id: spec.id.clone(),
            },
            body: body.clone(),
            closed: *closed,
        },
        core::Embed::Query { text, terms } => Embed::Query {
            text: text.clone(),
            terms: terms.as_ref().map(|terms| {
                terms
                    .iter()
                    .map(|term| match term {
                        core::CollectionTerm::Kind(name) => {
                            CollectionTerm::Kind { name: name.clone() }
                        }
                        core::CollectionTerm::StringEquals {
                            namespace,
                            key,
                            value,
                        } => CollectionTerm::StringEquals {
                            namespace: namespace.clone(),
                            key: key.clone(),
                            value: value.clone(),
                        },
                    })
                    .collect()
            }),
        },
        core::Embed::Interpreter { provider, args } => Embed::Interpreter {
            provider: provider.clone(),
            args: args.clone(),
        },
    }
}
