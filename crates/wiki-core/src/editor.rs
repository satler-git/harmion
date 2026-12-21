//! Editor segmentation and assembly around table/embed/code widgets.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentKind {
    Text,
    Widget,
    Code,
}

#[derive(Debug, Clone, Copy)]
pub struct EditorBlock {
    pub start: usize,
    pub end: usize,
    pub widget: bool,
    pub code: bool,
    pub index: usize,
}

#[derive(Debug, Clone)]
pub struct EditorSegment {
    pub kind: SegmentKind,
    pub start: usize,
    pub end: usize,
    pub separator_start: usize,
    pub block_index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorLayout {
    pub body: String,
    pub widget_starts: Vec<i32>,
    pub segment_starts: Vec<i32>,
}

fn separator_start(body: &str, start: usize) -> usize {
    if start == 0 {
        return start;
    }
    if start >= 2
        && body.as_bytes().get(start - 2) == Some(&b'\r')
        && body.as_bytes().get(start - 1) == Some(&b'\n')
    {
        start - 2
    } else if body.as_bytes().get(start - 1) == Some(&b'\n') {
        start - 1
    } else {
        start
    }
}

/// Split at tables, embeds and code fences. Text runs surround them.
pub fn editor_segments(body: &str, blocks: &[EditorBlock]) -> Vec<EditorSegment> {
    let widgets: Vec<&EditorBlock> = blocks
        .iter()
        .filter(|block| block.widget || block.code)
        .collect();
    if widgets.is_empty() {
        return vec![EditorSegment {
            kind: SegmentKind::Text,
            start: 0,
            end: body.len(),
            separator_start: 0,
            block_index: None,
        }];
    }
    let mut segments = Vec::new();
    let mut cursor = 0usize;
    for widget in widgets {
        let separator = separator_start(body, widget.start);
        let owned = if separator >= cursor {
            separator
        } else {
            widget.start
        };
        if owned > cursor {
            segments.push(EditorSegment {
                kind: SegmentKind::Text,
                start: cursor,
                end: owned,
                separator_start: cursor,
                block_index: None,
            });
        }
        segments.push(EditorSegment {
            kind: if widget.code {
                SegmentKind::Code
            } else {
                SegmentKind::Widget
            },
            start: widget.start,
            end: widget.end,
            separator_start: owned,
            block_index: Some(widget.index),
        });
        cursor = widget.end;
    }
    if cursor < body.len() {
        segments.push(EditorSegment {
            kind: SegmentKind::Text,
            start: cursor,
            end: body.len(),
            separator_start: cursor,
            block_index: None,
        });
    }
    if segments
        .first()
        .is_none_or(|segment| segment.kind != SegmentKind::Text)
    {
        segments.insert(
            0,
            EditorSegment {
                kind: SegmentKind::Text,
                start: 0,
                end: 0,
                separator_start: 0,
                block_index: None,
            },
        );
    }
    if segments
        .last()
        .is_none_or(|segment| segment.kind != SegmentKind::Text)
    {
        segments.push(EditorSegment {
            kind: SegmentKind::Text,
            start: body.len(),
            end: body.len(),
            separator_start: body.len(),
            block_index: None,
        });
    }
    segments
}

/// A safe substring for layout: an invalid or non-boundary range yields "".
/// Segment offsets arrive over FFI, so a malformed value must not panic (CF-5).
fn slice(base: &str, start: usize, end: usize) -> &str {
    if start <= end && base.is_char_boundary(start) && base.is_char_boundary(end) {
        &base[start..end]
    } else {
        ""
    }
}

/// Assemble the body from fixed widget slices and current text runs.
pub fn layout_editor(
    base_body: &str,
    segments: &[EditorSegment],
    texts: &[String],
) -> EditorLayout {
    let mut out = String::new();
    let mut widget_starts = vec![-1i32; segments.len()];
    let mut segment_starts = vec![-1i32; segments.len()];
    for (index, segment) in segments.iter().enumerate() {
        match segment.kind {
            SegmentKind::Text => {
                let text = texts.get(index).map_or("", String::as_str);
                if !text.is_empty() && !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                segment_starts[index] = out.len() as i32;
                out.push_str(text);
            }
            SegmentKind::Widget => {
                let separator_length = segment.start.saturating_sub(segment.separator_start);
                if !out.is_empty() && !out.ends_with('\n') && separator_length == 0 {
                    out.push('\n');
                }
                widget_starts[index] = (out.len() + separator_length) as i32;
                segment_starts[index] = widget_starts[index];
                if separator_length > 0 {
                    out.push_str(slice(base_body, segment.separator_start, segment.start));
                }
                out.push_str(slice(base_body, segment.start, segment.end));
            }
            SegmentKind::Code => {
                let separator_length = segment.start.saturating_sub(segment.separator_start);
                if !out.is_empty() && !out.ends_with('\n') && separator_length == 0 {
                    out.push('\n');
                }
                if separator_length > 0 {
                    out.push_str(slice(base_body, segment.separator_start, segment.start));
                }
                segment_starts[index] = out.len() as i32;
                let text = texts
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| slice(base_body, segment.start, segment.end).to_owned());
                out.push_str(&text);
            }
        }
    }
    EditorLayout {
        body: out,
        widget_starts,
        segment_starts,
    }
}

/// The line range to delete for an embed at `start` with `length` characters.
pub fn embed_removal_range(body: &str, start: usize, length: usize) -> Option<(usize, usize)> {
    if length == 0 || start >= body.len() {
        return None;
    }
    let content_end = (start + length).min(body.len());
    let line_start = body[..start].rfind('\n').map_or(0, |index| index + 1);
    let line_end = body[content_end..]
        .find('\n')
        .map_or(body.len(), |index| content_end + index + 1);
    (line_end > line_start).then_some((line_start, line_end))
}

#[cfg(test)]
mod tests {
    #[test]
    fn malformed_segment_offsets_do_not_panic() {
        use super::*;
        // Offsets arrive over FFI and can be out of order or past the end (CF-5).
        let segments = vec![
            EditorSegment {
                kind: SegmentKind::Widget,
                start: 1,
                end: 3,
                separator_start: 2,
                block_index: Some(0),
            },
            EditorSegment {
                kind: SegmentKind::Code,
                start: 99,
                end: 4,
                separator_start: 50,
                block_index: Some(1),
            },
            EditorSegment {
                kind: SegmentKind::Text,
                start: 0,
                end: 1,
                separator_start: 0,
                block_index: None,
            },
        ];
        let layout = layout_editor("aé", &segments, &[]);
        assert!(layout.body.len() < 64);
    }

    use super::*;

    #[test]
    fn splits_and_assembles_around_a_table() {
        let body = "a\n| x |\nb";
        let table_start = 2;
        let table_end = 7;
        let blocks = [EditorBlock {
            start: table_start,
            end: table_end,
            widget: true,
            code: false,
            index: 0,
        }];
        let segments = editor_segments(body, &blocks);
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0].kind, SegmentKind::Text);
        assert_eq!(segments[1].kind, SegmentKind::Widget);
        let layout = layout_editor(
            body,
            &segments,
            &["a".to_owned(), String::new(), "b".to_owned()],
        );
        assert_eq!(layout.body, "a\n| x |\nb");
    }

    #[test]
    fn empty_text_runs_keep_both_ends_editable() {
        let body = "| x |";
        let blocks = [EditorBlock {
            start: 0,
            end: 5,
            widget: true,
            code: false,
            index: 0,
        }];
        let segments = editor_segments(body, &blocks);
        assert_eq!(segments.first().unwrap().kind, SegmentKind::Text);
        assert_eq!(segments.last().unwrap().kind, SegmentKind::Text);
    }

    #[test]
    fn removes_the_embed_line() {
        assert_eq!(embed_removal_range("a\n![[x]]\nb", 2, 6), Some((2, 9)));
    }
}
