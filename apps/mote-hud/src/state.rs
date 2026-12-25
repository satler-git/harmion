use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    List,
    Capture,
}

impl Mode {
    pub(super) fn size(self) -> (i32, i32) {
        (SURFACE_W, SURFACE_H)
    }

    pub(super) fn input(self) -> Vec<RectI> {
        let (w, h) = match self {
            Mode::List => (PANEL_W, PANEL_H),
            Mode::Capture => (CAPTURE_W, CAPTURE_H),
        };
        vec![RectI::new(
            ((SURFACE_W as f32 - w) / 2.0) as i32,
            ((SURFACE_H as f32 - h) / 2.0) as i32,
            w as i32,
            h as i32,
        )]
    }
}

/// The archive axis. Snoozed sits before Inbox so the middle view is the
/// default and `H` / `L` step away from it in either direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ArchiveView {
    Snoozed,
    Inbox,
    Archived,
}

impl ArchiveView {
    pub(super) const ORDER: [Self; 3] = [Self::Snoozed, Self::Inbox, Self::Archived];

    pub(super) const fn index(self) -> usize {
        match self {
            Self::Snoozed => 0,
            Self::Inbox => 1,
            Self::Archived => 2,
        }
    }

    pub(super) fn next(self) -> Self {
        Self::ORDER[(self.index() + 1) % Self::ORDER.len()]
    }

    pub(super) fn previous(self) -> Self {
        Self::ORDER[(self.index() + Self::ORDER.len() - 1) % Self::ORDER.len()]
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Snoozed => "Snoozed",
            Self::Inbox => "Inbox",
            Self::Archived => "Archived",
        }
    }
}

/// The archive view and the pin filter are independent: a pinned capture is
/// pinned in any view. Same pairing as the Android filter and `mote-core`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ListFilter {
    pub(super) view: ArchiveView,
    pub(super) pinned: bool,
}

impl ListFilter {
    pub(super) const fn inbox() -> Self {
        Self {
            view: ArchiveView::Inbox,
            pinned: false,
        }
    }

    pub(super) fn matches(self, capture: &Capture, now: i64) -> bool {
        let view_matches = match self.view {
            ArchiveView::Snoozed => capture.is_snoozed(now),
            ArchiveView::Inbox => !capture.archived && !capture.is_snoozed(now),
            ArchiveView::Archived => capture.archived,
        };
        view_matches && (!self.pinned || capture.pinned)
    }

    /// The time this view uses for the row and its day header. Snoozed rows
    /// show their deadline; Inbox rows that came back show their return time.
    pub(super) fn time_of(self, capture: &Capture, now: i64) -> i64 {
        match self.view {
            ArchiveView::Snoozed => capture
                .snoozed_until_micros
                .unwrap_or_else(|| capture.created_at()),
            ArchiveView::Inbox | ArchiveView::Archived => capture.inbox_time(now),
        }
    }

    /// Pending captures are neither archived nor pinned, so they only appear
    /// in the unfiltered Inbox.
    pub(super) fn keeps_pending(self) -> bool {
        self.view == ArchiveView::Inbox && !self.pinned
    }

    pub(super) fn label(self) -> &'static str {
        if !self.pinned {
            return self.view.label();
        }
        match self.view {
            ArchiveView::Snoozed => "Snoozed・Pinned",
            ArchiveView::Inbox => "Inbox・Pinned",
            ArchiveView::Archived => "Archived・Pinned",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LastCursor {
    pub(super) id: String,
    pub(super) used_at_micros: i64,
}

/// One unfinished reply, kept with the capture it answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ReplyDraft {
    pub(super) reply_to: String,
    pub(super) body: String,
}

/// The sheet that was open when the HUD was last closed. It is only resumed
/// for a plain summon, so opening a specific capture keeps its detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DraftResume {
    Capture,
    Reply { reply_to: String },
}

/// The text of the sheets that were closed before they were saved. It is
/// written after every change, so closing the HUD (or the daemon) does not lose
/// what was typed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Drafts {
    #[serde(default)]
    pub(super) capture: String,
    /// One unfinished reply for each capture. A reply is only restored on the
    /// capture it answers.
    #[serde(default)]
    pub(super) replies: Vec<ReplyDraft>,
    /// Set while a compose sheet holds unsent text, so the next summon can
    /// show the same sheet instead of only restoring its text.
    #[serde(default)]
    pub(super) resume: Option<DraftResume>,
}

impl Drafts {
    pub(super) fn capture_body(&self) -> String {
        self.capture.clone()
    }

    pub(super) fn reply_body(&self, reply_to: &str) -> String {
        self.replies
            .iter()
            .find(|draft| draft.reply_to == reply_to)
            .map(|draft| draft.body.clone())
            .unwrap_or_default()
    }

    pub(super) fn resume(&self) -> Option<DraftResume> {
        self.resume.clone()
    }

    pub(super) fn set_resume(&mut self, resume: Option<DraftResume>) {
        self.resume = resume;
        self.drop_stale_resume();
    }

    /// Stores the text of a sheet. Whitespace alone is not a draft; clearing
    /// the input is how the user discards one.
    pub(super) fn record(&mut self, reply_to: Option<&str>, body: &str) {
        if body.trim().is_empty() {
            self.clear(reply_to);
            return;
        }
        match reply_to {
            Some(id) if is_hex_id(id) => {
                if let Some(draft) = self.replies.iter_mut().find(|draft| draft.reply_to == id) {
                    draft.body = body.to_owned();
                } else {
                    self.replies.push(ReplyDraft {
                        reply_to: id.to_owned(),
                        body: body.to_owned(),
                    });
                }
            }
            Some(_) => {}
            None => self.capture = body.to_owned(),
        }
        self.resume = match reply_to {
            Some(id) if is_hex_id(id) => Some(DraftResume::Reply {
                reply_to: id.to_owned(),
            }),
            None => Some(DraftResume::Capture),
            Some(_) => None,
        };
    }

    /// Drops a saved draft after it was sent, or after its text was erased.
    pub(super) fn clear(&mut self, reply_to: Option<&str>) {
        match reply_to {
            Some(id) => {
                self.clear_reply(id);
                if matches!(&self.resume, Some(DraftResume::Reply { reply_to }) if reply_to == id) {
                    self.resume = None;
                }
            }
            None => {
                self.capture.clear();
                if matches!(self.resume, Some(DraftResume::Capture)) {
                    self.resume = None;
                }
            }
        }
    }

    pub(super) fn clear_reply(&mut self, id: &str) {
        self.replies.retain(|draft| draft.reply_to != id);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.capture.is_empty() && self.replies.is_empty() && self.resume.is_none()
    }

    /// A resume marker that points at text which is no longer there would open
    /// an empty sheet.
    pub(super) fn drop_stale_resume(&mut self) {
        let valid = match &self.resume {
            Some(DraftResume::Capture) => !self.capture.is_empty(),
            Some(DraftResume::Reply { reply_to }) => {
                self.replies.iter().any(|draft| draft.reply_to == *reply_to)
            }
            None => return,
        };
        if !valid {
            self.resume = None;
        }
    }

    pub(super) fn normalize(&mut self) {
        if self.capture.trim().is_empty() {
            self.capture.clear();
        }
        self.replies
            .retain(|draft| !draft.body.trim().is_empty() && is_hex_id(&draft.reply_to));
        // A file written by an older build may hold two drafts for one capture.
        let mut seen = std::collections::HashSet::new();
        let mut deduped = Vec::with_capacity(self.replies.len());
        for draft in self.replies.drain(..).rev() {
            if seen.insert(draft.reply_to.clone()) {
                deduped.push(draft);
            }
        }
        deduped.reverse();
        self.replies = deduped;
        self.drop_stale_resume();
    }
}

/// The daemon's draft state, shared by every surface it opens.
#[derive(Clone, Copy)]
pub(super) struct DraftStore {
    pub(super) drafts: Signal<Drafts>,
    pub(super) persist: bool,
}

impl DraftStore {
    pub(super) fn empty(persist: bool) -> Self {
        Self {
            drafts: signal(Drafts::default()),
            persist,
        }
    }

    pub(super) fn capture_body(self) -> String {
        self.drafts.get_untracked().capture_body()
    }

    pub(super) fn reply_body(self, reply_to: &str) -> String {
        self.drafts.get_untracked().reply_body(reply_to)
    }

    pub(super) fn resume(self) -> Option<DraftResume> {
        self.drafts.get_untracked().resume()
    }

    pub(super) fn set_resume(self, resume: Option<DraftResume>) {
        let mut drafts = self.drafts.get_untracked();
        drafts.set_resume(resume);
        self.drafts.set(drafts);
        self.save();
    }

    pub(super) fn record(self, reply_to: Option<&str>, body: &str) {
        let mut drafts = self.drafts.get_untracked();
        drafts.record(reply_to, body);
        self.drafts.set(drafts);
        self.save();
    }

    pub(super) fn clear(self, reply_to: Option<&str>) {
        let mut drafts = self.drafts.get_untracked();
        drafts.clear(reply_to);
        self.drafts.set(drafts);
        self.save();
    }

    pub(super) fn save(self) {
        if self.persist {
            save_drafts(&self.drafts.get_untracked());
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct UiState {
    pub(super) query: Signal<String>,
    pub(super) selected: Signal<usize>,
    pub(super) selected_id: Signal<Option<String>>,
    /// The cursor of the previous summon. It outlives the surface (and the
    /// process, through `hud-cursor.json`), so the list opens on the last
    /// capture instead of the top while the cursor is still fresh.
    pub(super) last_cursor: Signal<Option<LastCursor>>,
    /// Whether this state belongs to the daemon and may write the cursor file.
    pub(super) persist_cursor: bool,
    /// The text of closed, unsaved sheets. It outlives the surface so the next
    /// summon can continue where the last one stopped.
    pub(super) drafts: DraftStore,
    pub(super) search: NodeRef,
    pub(super) search_focused: Signal<bool>,
    pub(super) root: NodeRef,
    pub(super) list: NodeRef,
    pub(super) detail: Signal<Option<String>>,
    pub(super) command: Signal<bool>,
    pub(super) command_query: Signal<String>,
    pub(super) command_selected: Signal<usize>,
    pub(super) command_search: NodeRef,
    pub(super) confirm: Signal<Option<String>>,
    pub(super) confirm_delete: Signal<bool>,
    pub(super) reply: Signal<Option<String>>,
    pub(super) snooze: Signal<Option<String>>,
    pub(super) snooze_input: Signal<String>,
    pub(super) snooze_input_ref: NodeRef,
    pub(super) snooze_focused: Signal<bool>,
    pub(super) snooze_error: Signal<Option<String>>,
    /// The status mark is hovered while the indicator is abnormal.
    pub(super) status_hovered: Signal<bool>,
    /// The status popover was clicked open, so it stays while the pointer leaves.
    pub(super) status_open: Signal<bool>,
    /// The status popover's error detail section is expanded.
    pub(super) status_detail_open: Signal<bool>,
    /// The error log was just copied (the copy button shows a check briefly).
    pub(super) status_copied: Signal<bool>,
    /// The transient message shown after an error or Wiki result. It is
    /// cleared by a timer and never takes layout space.
    pub(super) toast: Signal<Option<ToastMessage>>,
    pub(super) capture_open: Signal<bool>,
    pub(super) help: Signal<bool>,
    pub(super) filter: Signal<ListFilter>,
    pub(super) process: Signal<Option<String>>,
    pub(super) process_selected: Signal<usize>,
    pub(super) scroll_y: Signal<f32>,
    pub(super) detail_scroll: NodeRef,
    pub(super) wiki_selection: Signal<Vec<String>>,
    pub(super) wiki_sources: Signal<Vec<Capture>>,
    pub(super) wiki_open: Signal<bool>,
    pub(super) wiki_month: Signal<Option<time::Date>>,
    pub(super) wiki_date: Signal<Option<time::Date>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionBarMode {
    Capture,
    Selection,
    Overlay,
}

impl UiState {
    pub(super) fn new() -> Self {
        Self::with_last_cursor(signal(None), DraftStore::empty(false), false)
    }

    pub(super) fn with_last_cursor(
        last_cursor: Signal<Option<LastCursor>>,
        drafts: DraftStore,
        persist_cursor: bool,
    ) -> Self {
        Self {
            query: signal(String::new()),
            selected: signal(0usize),
            selected_id: signal(None),
            last_cursor,
            persist_cursor,
            drafts,
            search: node_ref(),
            search_focused: signal(false),
            root: node_ref(),
            list: node_ref(),
            detail: signal(None),
            command: signal(false),
            command_query: signal(String::new()),
            command_selected: signal(0usize),
            command_search: node_ref(),
            confirm: signal(None),
            confirm_delete: signal(false),
            reply: signal(None),
            snooze: signal(None),
            snooze_input: signal(String::new()),
            snooze_input_ref: node_ref(),
            snooze_focused: signal(false),
            snooze_error: signal(None),
            status_hovered: signal(false),
            status_open: signal(false),
            status_detail_open: signal(false),
            status_copied: signal(false),
            toast: signal(None),
            capture_open: signal(false),
            help: signal(false),
            filter: signal(ListFilter::inbox()),
            process: signal(None),
            process_selected: signal(0usize),
            scroll_y: signal(0.0f32),
            detail_scroll: node_ref(),
            wiki_selection: signal(Vec::new()),
            wiki_sources: signal(Vec::new()),
            wiki_open: signal(false),
            wiki_month: signal(None),
            wiki_date: signal(None),
        }
    }

    pub(super) fn has_overlay(self) -> bool {
        self.command.get()
            || self.confirm.get().is_some()
            || self.reply.get().is_some()
            || self.snooze.get().is_some()
            || self.wiki_open.get()
            || self.capture_open.get()
            || self.help.get()
            || self.process.get().is_some()
    }

    pub(super) fn action_bar_mode(self) -> ActionBarMode {
        if self.has_overlay() {
            ActionBarMode::Overlay
        } else if self.wiki_selection.get().is_empty() {
            ActionBarMode::Capture
        } else {
            ActionBarMode::Selection
        }
    }
}

pub(super) fn set_view(ui: UiState, view: ArchiveView) {
    let filter = ui.filter.get();
    if filter.view == view {
        return;
    }
    ui.filter.set(ListFilter { view, ..filter });
    reset_selection(ui);
}

pub(super) fn step_view(ui: UiState, forward: bool) {
    let filter = ui.filter.get();
    let view = if forward {
        filter.view.next()
    } else {
        filter.view.previous()
    };
    ui.filter.set(ListFilter { view, ..filter });
    reset_selection(ui);
}

pub(super) fn toggle_pin_filter(ui: UiState) {
    let filter = ui.filter.get();
    ui.filter.set(ListFilter {
        pinned: !filter.pinned,
        ..filter
    });
    reset_selection(ui);
}

pub(super) fn reset_selection(ui: UiState) {
    ui.selected.set(0);
    ui.selected_id.set(None);
    ui.wiki_selection.set(Vec::new());
    reset_scroll(ui);
}

/// Opens the capture sheet and remembers it for the next summon. A sheet with
/// no text yet is not resumed, so leaving an empty input does not reopen it.
pub(super) fn open_capture(ui: UiState) {
    let drafts = ui.drafts;
    let has_text = !drafts.capture_body().trim().is_empty();
    drafts.set_resume(has_text.then_some(DraftResume::Capture));
    ui.capture_open.set(true);
}

pub(super) fn close_capture(ui: UiState) {
    ui.capture_open.set(false);
    ui.drafts.set_resume(None);
    ui.root.focus();
}

/// Opens the reply sheet for one capture with its own draft.
pub(super) fn open_reply(ui: UiState, id: String) {
    let drafts = ui.drafts;
    let has_text = !drafts.reply_body(&id).trim().is_empty();
    drafts.set_resume(has_text.then(|| DraftResume::Reply {
        reply_to: id.clone(),
    }));
    ui.reply.set(Some(id));
}

pub(super) fn close_reply(ui: UiState) {
    ui.reply.set(None);
    ui.drafts.set_resume(None);
    ui.root.focus();
}
