use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProcessAction {
    Archive,
    Snooze,
    Copy,
    CopyImage,
    Reply,
    Select,
}

impl ProcessAction {
    pub(super) fn label(self, archived: bool) -> &'static str {
        match self {
            Self::Archive if archived => "アーカイブ解除",
            Self::Archive => "アーカイブ",
            Self::Snooze => "スヌーズ",
            Self::Copy => "コピー",
            Self::CopyImage => "画像をコピー",
            Self::Reply => "返信",
            Self::Select => "選択",
        }
    }

    pub(super) fn shortcut(self) -> &'static str {
        match self {
            Self::Archive => "a",
            Self::Snooze => "s",
            Self::Copy => "c",
            Self::CopyImage => "y",
            Self::Reply => "r",
            Self::Select => "x",
        }
    }
}

pub(super) fn open_process(session: &Session, ui: UiState) {
    if let Some(id) = current_capture_id(session, ui) {
        ui.process_selected.set(0);
        ui.process.set(Some(id));
        ui.root.focus();
    }
}

pub(super) fn process_actions(
    session: &Session,
    ui: UiState,
    capture: Option<&Capture>,
) -> Vec<ProcessAction> {
    let mut actions = vec![
        ProcessAction::Archive,
        ProcessAction::Snooze,
        ProcessAction::Copy,
        ProcessAction::Reply,
    ];
    if ui.filter.get().view == ArchiveView::Inbox
        && session.model().get().status == Status::Connected
        && capture.is_some_and(|capture| wiki_copy::eligible(capture, now()))
    {
        actions.push(ProcessAction::Select);
    }
    if capture.is_some_and(|capture| capture.photo_id.is_some()) {
        actions.push(ProcessAction::CopyImage);
    }
    actions
}

pub(super) fn activate_process(
    action: ProcessAction,
    session: &Session,
    ui: UiState,
    layer: &Rc<RefCell<Option<LayerHandle>>>,
) {
    let Some(capture) = ui.process.get().and_then(|id| capture_by_id(session, &id)) else {
        ui.process.set(None);
        return;
    };
    if (action == ProcessAction::Snooze && capture.archived)
        || !process_actions(session, ui, Some(&capture)).contains(&action)
    {
        return;
    }
    ui.process.set(None);
    ui.root.focus();
    match action {
        ProcessAction::Archive => {
            if capture.archived {
                session.unarchive(&capture.id);
            } else {
                session.archive(&capture.id);
                if ui.detail.get().is_some() {
                    ui.detail.set(None);
                    set_surface(layer, false);
                }
            }
        }
        ProcessAction::Snooze => open_snooze_for(ui, capture.id),
        ProcessAction::Copy => copy_text(copy_body(&capture)),
        ProcessAction::CopyImage => {
            if let Some(photo_id) = capture.photo_id {
                session.copy_photo(&photo_id);
            }
        }
        ProcessAction::Reply => open_reply(ui, capture.id),
        ProcessAction::Select => {
            let model = session.model().get();
            let filter = ui.filter.get();
            let visible = filtered_entries(&model, &ui.query.get(), filter, now())
                .iter()
                .any(
                    |entry| matches!(entry.kind, EntryKind::Capture(item) if item.id == capture.id),
                );
            if !visible {
                ui.query.set(String::new());
                session.search("");
                ui.filter.set(ListFilter::inbox());
            }
            ui.detail.set(None);
            ui.selected_id.set(Some(capture.id.clone()));
            ui.wiki_selection.set(vec![capture.id]);
        }
    }
}

pub(super) fn process_sheet(
    session: &Session,
    ui: UiState,
    layer: Rc<RefCell<Option<LayerHandle>>>,
) -> Div {
    let capture = ui.process.get().and_then(|id| capture_by_id(session, &id));
    let actions = process_actions(session, ui, capture.as_ref());
    let height = 248.0_f32 + 44.0_f32 * (actions.len() - 4) as f32;
    let selected = ui.process_selected.get().min(actions.len() - 1);
    let archived = capture.as_ref().is_some_and(|capture| capture.archived);
    let mut rows = div().w_full().flex().flex_col();
    for (index, action) in actions.into_iter().enumerate() {
        let enabled = capture.is_some() && (action != ProcessAction::Snooze || !archived);
        let session = session.clone();
        let layer = layer.clone();
        rows = rows.child(
            div()
                .h(44.0_f32)
                .w_full()
                .flex_none()
                .px(20.0_f32)
                .flex()
                .items_center()
                .bg(if index == selected {
                    rgb(SELECTED)
                } else {
                    Color::TRANSPARENT
                })
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_click(move |_| {
                    if !enabled {
                        return;
                    }
                    activate_process(action, &session, ui, &layer);
                })
                .child(ui_text(
                    action.label(archived),
                    12.0,
                    if enabled { TEXT } else { TEXT_MUTED },
                ))
                .child(div().flex_1())
                .child(mono_text(action.shortcut(), 10.5, TEXT_MUTED)),
        );
    }
    div()
        .w(600.0_f32)
        .h(height)
        .rounded(16.0_f32)
        .bg(rgb(PANEL))
        .border(1.0_f32)
        .border_color(rgb(BORDER))
        .shadow(BoxShadow {
            offset_y: 20.0,
            blur: 56.0,
            color: Color::from_rgba(0x05030888),
            ..Default::default()
        })
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(56.0_f32)
                .flex_none()
                .px(20.0_f32)
                .flex()
                .items_center()
                .child(ui_text("処理", 13.0, TEXT).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    div()
                        .cursor(CursorIcon::Pointer)
                        .on_click(move |_| {
                            ui.process.set(None);
                            ui.root.focus();
                        })
                        .child(icon(icons::CLOSE, 16.0_f32).text_color(rgb(TEXT_MUTED))),
                ),
        )
        .child(rows)
}
