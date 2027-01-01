//! Link model and link hit-testing for the editor proof.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use anti_webui::prelude::*;
use harmion_wiki_core::{InlineKind, inline_spans};

pub(crate) type TitleSet = Rc<RefCell<BTreeSet<String>>>;

pub(crate) fn title_set(titles: impl IntoIterator<Item = String>) -> TitleSet {
    Rc::new(RefCell::new(titles.into_iter().collect()))
}

/// Whether a body link names a wiki page or an external HTTP(S) URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkKind {
    Wiki,
    Web,
}

/// How a body link was activated (D-52).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkGesture {
    /// A plain click: the current tab.
    Current,
    /// The primary modifier (Ctrl/Cmd) or a middle click: a background tab in
    /// this window.
    Background,
    /// The command palette's `Shift+Enter`: a new background tab in this
    /// window without switching to it.
    BackgroundNew,
    /// The primary modifier plus Shift: a new foreground tab in this window.
    NewTab,
    /// A new window opened in the foreground.
    NewWindow,
    /// Shift-click (or the palette's smart send): a background tab in the
    /// most recently focused other window, creating one when none exists.
    SendToWindow,
}

/// Where a clicked wiki link sits in the host body. The chooser uses this to
/// normalize the clicked link to an `id:` reference without touching a stale
/// or shifted range. External links never carry this record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkClick {
    /// The editor the click came from. A tab body and an in-place embed each
    /// have their own editor, so normalization edits this one, not the tab's.
    pub(crate) editor: EditorRef,
    /// Byte range of the whole `[[...]]` link.
    pub(crate) range: Range<usize>,
    /// The raw `[[...]]` target, the part before `|`.
    pub(crate) target: String,
    /// The displayed label: the authored label, or the target when unlabelled.
    pub(crate) label: String,
    /// The link source exactly as it was clicked.
    pub(crate) source: String,
}

/// One body link activation: the Wiki target or web destination, the click
/// gesture and, for host-body wiki links, the clicked source location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkActivation {
    /// The document buffer the clicked link belongs to. A tab body passes the
    /// tab's buffer id; an editable embed passes the target buffer's id (the
    /// embedding side wires this when it builds its `editor_view` call).
    pub(crate) source_id: String,
    /// The raw `[[...]]` target (the part before `|`), or the validated
    /// HTTP(S) destination for a `Web` activation.
    pub(crate) target: String,
    pub(crate) kind: LinkKind,
    pub(crate) gesture: LinkGesture,
    /// Wiki links carry the source location used by the chooser. External
    /// links do not normalize anything, so this is `None` for `Web`.
    pub(crate) click: Option<LinkClick>,
}

/// A link click claimed at `pointer_down`, before the editor places the caret.
/// `pointer_up` without a drag activates it; a drag keeps the normal text
/// selection gesture instead.
pub(super) struct PendingLinkClick {
    pub(super) activation: LinkActivation,
    pub(super) position: PointF,
    pub(super) button: PointerButton,
}

/// Opens a body link. The activation carries the source buffer id and, for a
/// host-body click, the clicked editor and link location, so the shell can
/// normalize the link in the right buffer and editor.
pub(crate) type LinkOpener = Rc<dyn Fn(&LinkActivation)>;

/// The inline link under the pointer, with the information the activation
/// needs. A wiki link carries its normalization range; a web link carries only
/// the validated browser destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkHit {
    pub(crate) kind: LinkKind,
    pub(crate) target: String,
    pub(crate) click: Option<LinkClick>,
}

/// The gesture a click asks for. The primary modifier (Ctrl/Cmd) wins over
/// Shift: Ctrl+Shift+click opens a foreground tab, Ctrl+click a background
/// tab, and Shift+click sends the page to another window (or opens one when
/// no other window exists).
pub(crate) fn link_gesture(modifiers: Modifiers) -> LinkGesture {
    if modifiers.primary() {
        if modifiers.shift {
            LinkGesture::NewTab
        } else {
            LinkGesture::Background
        }
    } else if modifiers.shift {
        LinkGesture::SendToWindow
    } else {
        LinkGesture::Current
    }
}

/// The wiki or web link at a byte of the text, from the inline spans. A
/// non-link byte or a link without a target returns `None`.
pub(super) fn link_hit_at(text: &str, at: usize, editor: EditorRef) -> Option<LinkHit> {
    let spans = inline_spans(text);
    let index = spans.iter().position(|span| {
        matches!(span.kind, InlineKind::Link | InlineKind::WebLink)
            && (span.start..span.end).contains(&at)
    })?;
    let span = &spans[index];
    let target = span
        .target
        .as_ref()
        .filter(|target| !target.trim().is_empty())?
        .clone();
    if span.kind == InlineKind::WebLink {
        return Some(LinkHit {
            kind: LinkKind::Web,
            target,
            click: None,
        });
    }
    let label = span.label.clone().unwrap_or_else(|| target.clone());
    let mut start = span.start;
    let mut end = span.end;
    // A labelled link has its target hidden before the label; the syntax
    // markers are `[[` and `]]`. Adjacent bold/italic markers are not part of
    // the link.
    if index > 0 {
        let hidden = &spans[index - 1];
        if hidden.kind == InlineKind::Hidden && hidden.end == start {
            start = hidden.start;
        }
    }
    if let Some(marker) = spans.iter().rev().find(|candidate| {
        candidate.kind == InlineKind::Marker
            && candidate.end == start
            && text.get(candidate.start..candidate.end) == Some("[[")
    }) {
        start = marker.start;
    }
    // An empty label (`[[target|]]`) has a `|` marker between the link span
    // and `]]`; include it so the whole source is replaced.
    if let Some(marker) = spans.iter().find(|candidate| {
        candidate.kind == InlineKind::Marker
            && candidate.start == end
            && text.get(candidate.start..candidate.end) == Some("|")
    }) {
        end = marker.end;
    }
    if let Some(marker) = spans.iter().find(|candidate| {
        candidate.kind == InlineKind::Marker
            && candidate.start == end
            && text.get(candidate.start..candidate.end) == Some("]]")
    }) {
        end = marker.end;
    }
    let click = LinkClick {
        editor,
        range: start..end,
        target: target.clone(),
        label,
        source: text.get(start..end)?.to_owned(),
    };
    Some(LinkHit {
        kind: LinkKind::Wiki,
        target,
        click: Some(click),
    })
}

/// The wiki link target at a byte of the text. A web link, a non-link byte or
/// a link without a target returns `None`.
#[cfg(test)]
pub(super) fn link_at(text: &str, at: usize) -> Option<String> {
    let spans = inline_spans(text);
    spans
        .into_iter()
        .find(|span| span.kind == InlineKind::Link && (span.start..span.end).contains(&at))
        .and_then(|span| span.target)
        .filter(|target| !target.trim().is_empty())
}

/// Whether a wiki link target names a page the title set does not know. `id:`
/// targets name a Content and cannot be proven missing; a `#fragment` is not
/// part of the page title. The title set holds both titles and aliases.
pub(super) fn link_is_missing(target: &str, titles: &BTreeSet<String>) -> bool {
    let target = target.trim();
    if target.starts_with("id:") {
        return false;
    }
    let title = target.split('#').next().unwrap_or(target).trim();
    !titles.contains(title)
}
