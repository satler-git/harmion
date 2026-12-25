use super::*;
use std::cell::Cell;

/// A single-operation failure or Wiki result stays on screen for this long
/// without moving the list, then the top-left mark keeps the abnormal state.
pub(super) const TOAST_DURATION: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ToastMessage {
    pub(super) text: String,
    pub(super) warning: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SeenNotices {
    pub(super) error_seq: u64,
    pub(super) wiki_seq: u64,
}

impl SeenNotices {
    pub(super) fn current(model: &Model) -> Self {
        Self {
            error_seq: model.error_seq,
            wiki_seq: model.wiki_message_seq,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToastStep {
    Idle,
    Wait(Duration),
    Clear,
}

/// What the timer should do for the current toast deadline.
pub(super) fn toast_step(deadline: Option<Instant>, now: Instant) -> ToastStep {
    match deadline {
        None => ToastStep::Idle,
        Some(until) if now < until => ToastStep::Wait(until - now),
        Some(_) => ToastStep::Clear,
    }
}

/// Returns a toast only when an error or Wiki message is newer than the one
/// already seen. Re-reading the same state on every model refresh must not
/// replay the message.
pub(super) fn take_notice(seen: &mut SeenNotices, model: &Model) -> Option<ToastMessage> {
    let mut notice = None;
    if model.error_seq != seen.error_seq {
        seen.error_seq = model.error_seq;
        if let Some(error) = model.error.as_deref() {
            notice = Some(ToastMessage {
                text: error_label(error).to_owned(),
                warning: true,
            });
        }
    }
    if model.wiki_message_seq != seen.wiki_seq {
        seen.wiki_seq = model.wiki_message_seq;
        if notice.is_none()
            && let Some(message) = model.wiki_message.as_deref()
        {
            notice = Some(ToastMessage {
                text: message.to_owned(),
                warning: false,
            });
        }
    }
    notice
}

pub(super) fn error_label(error: &str) -> &'static str {
    if error.contains("OAuth")
        || error.contains("authentication")
        || error.contains("認証")
        || error.contains("承認")
    {
        "mote connect で再接続"
    } else if error.contains("Connection refused") || error.contains("Io(") {
        "ノードに接続できません"
    } else if error.contains("保存") || error.contains("削除") || error.contains("変更") {
        "操作を保存できませんでした"
    } else {
        "操作できませんでした"
    }
}

pub(super) fn connection_label(model: &Model) -> &'static str {
    match model.status {
        Status::Connected => "接続済み",
        Status::Connecting => "接続中",
        Status::Offline if model.from_cache => "前回の一覧",
        Status::Offline => "オフライン",
        Status::NoCredentials => "未接続",
    }
}

/// Connection trouble, an operation failure, or an unsent Capture is enough
/// to turn the top-left mark into the warning colour.
pub(super) fn indicator_warning(model: &Model) -> bool {
    model.status != Status::Connected && model.status != Status::Connecting
        || model.error.is_some()
        || !model.pending.is_empty()
        || model.from_cache
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StatusInfo {
    pub(super) connection: &'static str,
    pub(super) error: Option<&'static str>,
    pub(super) pending: usize,
    pub(super) can_retry: bool,
}

pub(super) fn status_info(model: &Model) -> StatusInfo {
    let connection = connection_label(model);
    let error = model
        .error
        .as_deref()
        .map(error_label)
        .or_else(|| (model.status == Status::NoCredentials).then_some("mote connect で再接続"));
    StatusInfo {
        connection,
        error,
        pending: model.pending.len(),
        can_retry: indicator_warning(model),
    }
}

/// Watches the model for new errors and Wiki results, shows a transient toast
/// for each one, and clears the status popover when the state returns to
/// normal. The effect lives as long as the list surface.
pub(super) fn install_status_notices(session: &Session, ui: UiState) {
    let session = session.clone();
    let seen = Rc::new(RefCell::new(SeenNotices::current(
        &session.model().get_untracked(),
    )));
    let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
    effect(move || {
        let model = session.model().get();
        if !indicator_warning(&model) {
            ui.status_hovered.set(false);
            ui.status_open.set(false);
        }
        let notice = {
            let mut seen = seen.borrow_mut();
            take_notice(&mut seen, &model)
        };
        let now = Instant::now();
        if let Some(notice) = notice {
            ui.toast.set(Some(notice));
            deadline.set(Some(now + TOAST_DURATION));
        }
        match toast_step(deadline.get(), now) {
            ToastStep::Idle => {}
            ToastStep::Wait(remaining) => {
                let until = deadline.get().expect("a wait has a deadline");
                let slot = deadline.clone();
                let ui_toast = ui.toast;
                set_timeout(remaining, move || {
                    if slot.get() == Some(until) {
                        slot.set(None);
                        ui_toast.set(None);
                    }
                });
            }
            ToastStep::Clear => {
                deadline.set(None);
                ui.toast.set(None);
            }
        }
    });
}

pub(super) fn status_mark(ui: UiState, session: Option<Session>) -> Div {
    let Some(session) = session else {
        return div()
            .w(18.0_f32)
            .h(18.0_f32)
            .flex_none()
            .relative()
            .child(mark());
    };
    let hover_session = session.clone();
    let click_session = session.clone();
    div()
        .w(18.0_f32)
        .h(18.0_f32)
        .flex_none()
        .relative()
        .on_hover(move |hovered| {
            let warning = indicator_warning(&hover_session.model().get_untracked());
            ui.status_hovered.set(hovered && warning);
        })
        .on_click(move |_| {
            if indicator_warning(&click_session.model().get_untracked()) {
                let open = !ui.status_open.get_untracked();
                ui.status_open.set(open);
                if !open {
                    ui.status_hovered.set(false);
                }
            }
        })
        .child(dyn_view({
            let session = session.clone();
            move || {
                let model = session.model().get();
                if indicator_warning(&model) {
                    mark_in(WARNING)
                } else {
                    mark()
                }
            }
        }))
        .child(dyn_view({
            let session = session.clone();
            move || {
                let model = session.model().get();
                let open = indicator_warning(&model)
                    && !ui.has_overlay()
                    && (ui.status_hovered.get() || ui.status_open.get());
                if !open {
                    return div();
                }
                status_popover(&session, status_info(&model))
            }
        }))
}

pub(super) fn status_popover(session: &Session, info: StatusInfo) -> Div {
    let mut card = div()
        .absolute()
        .left(0.0_f32)
        .top(28.0_f32)
        .w(272.0_f32)
        .z_index(30)
        .rounded(10.0_f32)
        .bg(rgb(RAISED))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 10.0,
            blur: 24.0,
            color: Color::from_rgba(0x05030899),
            ..Default::default()
        })
        .p(12.0_f32)
        .flex()
        .flex_col()
        .gap(6.0_f32)
        .on_click(|event| event.stop_propagation())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(6.0_f32)
                .child(
                    div()
                        .w(6.0_f32)
                        .h(6.0_f32)
                        .rounded(3.0_f32)
                        .bg(rgb(WARNING)),
                )
                .child(ui_text(info.connection, 11.0, TEXT_SECONDARY)),
        );
    if let Some(error) = info.error {
        card = card.child(
            ui_text(error, 11.0, WARNING)
                .line_height(LineHeight::Px(16.0))
                .w_full(),
        );
    }
    if info.pending > 0 {
        card = card.child(ui_text(format!("未送信 {}", info.pending), 10.5, WARNING));
    }
    if info.can_retry {
        let session = session.clone();
        card = card.child(
            div().w_full().flex().justify_end().child(
                div()
                    .h(26.0_f32)
                    .px(10.0_f32)
                    .rounded(6.0_f32)
                    .bg(rgb(0x241e31))
                    .flex()
                    .items_center()
                    .cursor(CursorIcon::Pointer)
                    .on_click(move |event| {
                        event.stop_propagation();
                        session.refresh();
                    })
                    .child(ui_text("再試行", 10.5, TEXT_SECONDARY)),
            ),
        );
    }
    card
}

pub(super) fn toast_overlay(ui: UiState, bottom: f32) -> Div {
    div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .bottom(bottom)
        .z_index(15)
        .flex()
        .justify_center()
        .pointer_events_none()
        .child(show(
            move || ui.toast.get().is_some(),
            move || {
                let toast = ui.toast.get().unwrap_or(ToastMessage {
                    text: String::new(),
                    warning: false,
                });
                div()
                    .rounded(8.0_f32)
                    .bg(rgb(0x241e31))
                    .border(1.0_f32)
                    .border_color(if toast.warning {
                        Color::from_rgba(0xffcf7066)
                    } else {
                        rgb(BORDER)
                    })
                    .shadow(BoxShadow {
                        offset_y: 6.0,
                        blur: 18.0,
                        color: Color::from_rgba(0x05030899),
                        ..Default::default()
                    })
                    .px(12.0_f32)
                    .py(7.0_f32)
                    .child(ui_text(
                        toast.text,
                        11.0,
                        if toast.warning {
                            WARNING
                        } else {
                            TEXT_SECONDARY
                        },
                    ))
            },
        ))
}
