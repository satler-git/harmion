//! Embed model types shared by the editor proof and the Folio shell.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use anti_webui::prelude::*;
use harmion_wiki_core::{FenceSpec, LinkTarget};

use crate::editor_proof::{LinkOpener, TitleSet, title_set};
use crate::source::{Conflict, InterpreterDisplay};

/// One embed, owned so a widget can be built after the parse that found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EmbedRef {
    Page(LinkTarget),
    Fence { spec: FenceSpec, body: String },
    Query { text: String },
    Interpreter { provider: String, args: String },
}

/// An attachment original's display data. The bytes are `None` until the
/// original arrives (or when it could not be read); the filename and metadata
/// still come from the Content attributes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AttachmentContent {
    pub(crate) name: String,
    pub(crate) media_type: String,
    pub(crate) hash: String,
    /// Domain-separated proof that this Content references these bytes.
    pub(crate) binding: String,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) bytes: Option<Arc<[u8]>>,
    /// Why the original could not be read, when it is known. `None` while it
    /// is still pending or after it arrived.
    pub(crate) failure: Option<crate::source::AttachmentFailure>,
}

/// Completion of an attachment save on the UI thread: `Ok(Some(path))` saved,
/// `Ok(None)` cancelled, `Err(message)` failed.
pub(crate) type AttachmentSaveDone = Rc<dyn Fn(Result<Option<PathBuf>, String>)>;

/// The content an embed points at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EmbedContent {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: String,
    /// The syntax highlighting language; the cap shows it for snippet embeds only.
    pub(crate) language: String,
    pub(crate) body: String,
    /// An Interpreter answer that only covers part of the requested result.
    pub(crate) partial: bool,
    /// Interpreter v2 `displays[]`, rendered in order.
    pub(crate) displays: Vec<InterpreterDisplay>,
    /// Pretty-printed `data` JSON, shown when `displays` is empty.
    pub(crate) data_text: String,
    /// Interpreter v2 opaque watermark, shown quietly when present.
    pub(crate) watermark: Option<String>,
    /// Attachment metadata and bytes when `kind == "attachment"`.
    pub(crate) attachment: Option<AttachmentContent>,
}

/// One match of a `!{{ query }}` collection in Content ID order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CollectionItem {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) kind: String,
    pub(crate) body: String,
    /// The source list knows the page but its body could not be read.
    pub(crate) unreadable: bool,
}

/// The resolved value of a `!{{ query }}` collection. The query and terms stay
/// in the source line; this is the display-only result (D-19).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CollectionContent {
    pub(crate) query: String,
    pub(crate) items: Vec<CollectionItem>,
    /// Matches past the display limit.
    pub(crate) hidden: usize,
}

/// What a resolver knows about one embed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum EmbedState {
    Resolved(EmbedContent),
    Collection(CollectionContent),
    QueryInvalid,
    Unresolved,
    /// An Interpreter provider could not be reached (not connected, transport
    /// failure). Shown as a quiet one-line placeholder, not a danger state.
    InterpreterUnavailable,
    /// The provider registration changed since it was described. The source
    /// refreshed its description; the user re-runs with the new schema/digest.
    InterpreterMismatch {
        message: String,
    },
    /// A running call was cancelled (409 `interpreter_cancelled` or a local
    /// cancel). Shown as a quiet cancellation state, not an error.
    InterpreterCancelled,
    /// A call is in flight on a worker thread; the block offers cancel.
    InterpreterRunning {
        invocation_id: String,
    },
    /// An Interpreter provider answered with an error code and message.
    InterpreterError {
        code: Option<i64>,
        contract_code: String,
        message: String,
    },
}

/// The view handles for editing one embedded target in place. The target's
/// text is the shared `source` signal; `editor`, `host` and `cells` belong to
/// this occurrence only, so the same target can also be open in a tab or in
/// another embed without sharing editor state.
pub(crate) struct EmbedEdit {
    pub(crate) source: Signal<String>,
    pub(crate) editor: EditorRef,
    pub(crate) host: NodeRef,
    pub(crate) cells: Rc<RefCell<Vec<NodeRef>>>,
    pub(crate) titles: TitleSet,
    pub(crate) embeds: Rc<dyn EmbedResolver>,
    pub(crate) links: LinkOpener,
    pub(crate) on_change: Rc<dyn Fn(&str)>,
    /// The target buffer's own save failure, shown inside the embed so it is
    /// never confused with the host page's error.
    pub(crate) save_error: Signal<Option<String>>,
    /// The target buffer's revision conflict, shown inside the embed with the
    /// same two explicit actions as the page-level notice.
    pub(crate) conflict: Signal<Option<Conflict>>,
    /// The explicit conflict actions, wired to the target buffer's reload and
    /// overwrite paths.
    pub(crate) reload: Rc<dyn Fn()>,
    pub(crate) resume: Rc<dyn Fn()>,
    /// Called when this occurrence's editor receives focus.
    pub(crate) on_focus: Option<Rc<dyn Fn()>>,
}

/// Resolves embed targets for the decorator.
///
/// `resolve` runs on every decoration, so an implementation must answer from
/// memory and never start a synchronous RPC. The shell prefetches into a cache
/// when the body changes; the decorator only reads that cache.
pub(crate) trait EmbedResolver {
    fn resolve(&self, embed: &EmbedRef, depth: usize) -> EmbedState;

    /// Opens resolved content in the shell. The default does nothing.
    fn open(&self, _id: &str, _title: &str, _kind: &str) {}

    /// Whether a depth 1–2 target can be edited in place right now.
    fn is_editable(&self, _embed: &EmbedRef, _id: &str, _depth: usize) -> bool {
        false
    }

    /// The known page titles/aliases for styling links in read-only previews.
    fn titles(&self) -> TitleSet {
        title_set(std::iter::empty())
    }

    /// The editing view of a depth 1–2 target, or `None` for a read-only
    /// preview. `path` identifies this occurrence, so each embed in the
    /// document gets its own view handles over the shared buffer.
    fn edit(&self, _embed: &EmbedRef, _id: &str, _depth: usize, _path: &str) -> Option<EmbedEdit> {
        None
    }

    /// Re-runs an Interpreter embed. The default does nothing (the proof
    /// resolver has no provider); the shell invalidates its cache entry and
    /// lets the prefetch effect call the provider again.
    fn rerun(&self, _embed: &EmbedRef) {}

    /// Cancels a running Interpreter invocation through `interpreter-cancel`.
    fn cancel(&self, _invocation_id: &str) {}

    /// Opens an attachment image in the shell's full-screen viewer.
    fn open_attachment(
        &self,
        _name: &str,
        _bytes: &Arc<[u8]>,
        _width: Option<u32>,
        _height: Option<u32>,
    ) {
    }

    /// Copies an attachment original to the system clipboard.
    fn copy_attachment(
        &self,
        _name: &str,
        _bytes: &Arc<[u8]>,
        _media_type: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Saves an attachment original to a user-chosen file. `done` runs on the
    /// UI thread when the save dialog or fallback write finishes.
    fn save_attachment(&self, _name: &str, _bytes: &Arc<[u8]>, _done: AttachmentSaveDone) {}

    /// Shows a quiet transient notification in the shell.
    fn notify(&self, _message: &str) {}

    /// Opens an attachment original in an external application.
    fn open_attachment_external(&self, _name: &str, _bytes: &Arc<[u8]>, _media_type: &str) {}

    /// Retries reading a missing attachment original.
    fn retry_attachment(&self, _embed: &EmbedRef) {}

    /// Remembers that this embed occurrence is showing a pending attachment
    /// row, so the resolved image can anchor the scroll position.
    fn note_pending_attachment(&self, _path: &str) {}

    /// Whether this occurrence was showing a pending attachment row.
    fn take_pending_attachment(&self, _path: &str) -> bool {
        false
    }

    /// A per-window generation that advances whenever a menu opens or the
    /// shell sees an interaction outside it. Menus close when it moves.
    fn menu_generation(&self) -> Option<Signal<u64>> {
        None
    }

    /// Advances the menu generation (closing any other open menu) and returns
    /// the new value. The shell records that value for the menu it opens.
    fn claim_menu(&self) -> u64 {
        0
    }
}
