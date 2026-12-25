use super::*;
use anti_webui::core::Ui;
use anti_webui::core::event::*;
use anti_webui::core::geometry::{PointF, Scale, SizeI};
use anti_webui::core::tree::{Document, NodeId, NodeKind, with_doc};

#[test]
fn appending_to_the_clipboard_keeps_a_single_separator() {
    assert_eq!(join_clipboard(None, "二件目"), "二件目");
    assert_eq!(join_clipboard(Some(""), "二件目"), "二件目");
    assert_eq!(join_clipboard(Some("一件目"), "二件目"), "一件目\n二件目");
    assert_eq!(join_clipboard(Some("一件目\n"), "二件目"), "一件目\n二件目");
}

#[test]
fn a_remembered_capture_outside_the_inbox_falls_back_to_the_newest_row() {
    let mut model = fixture_model();
    model.captures[1].archived = true;
    let archived = model.captures[1].id.clone();
    model.captures[2].snoozed_until_micros = Some(now() + 3_600_000_000);
    let snoozed = model.captures[2].id.clone();
    let inbox = entries(&model, ListFilter::inbox(), now());
    assert_eq!(selected_index(&inbox, 0, Some(&archived)), 0);
    assert_eq!(selected_index(&inbox, 0, Some(&snoozed)), 0);
    assert_eq!(selected_index(&inbox, 0, Some(&entry_key(&inbox[1]))), 1);
}

#[test]
fn preview_wraps_but_does_not_mark_a_short_overflow_as_truncated() {
    let measure = |text: &str| text.chars().count().div_ceil(34).max(1);
    let body = "あ".repeat(40);
    let (_, lines, truncated) = fit_preview_with(&body, 3, false, &measure);
    assert_eq!(lines, 2);
    assert!(!truncated);
}

#[test]
fn preview_marks_three_line_clamp_as_truncated() {
    let measure = |text: &str| text.chars().count().div_ceil(34).max(1);
    let body = "あ".repeat(110);
    let (preview, lines, truncated) = fit_preview_with(&body, 3, false, &measure);
    assert_eq!(lines, 3);
    assert!(truncated);
    assert!(preview.ends_with('…'));
    // The ellipsis itself is part of what has to fit.
    assert!(measure(&preview) <= 3);
}

#[test]
fn fitting_uses_measured_width_not_character_count() {
    // Wide characters need more lines than the same number of narrow ones.
    let measure = |text: &str| {
        let width: usize = text
            .chars()
            .map(|character| if character.is_ascii() { 1 } else { 2 })
            .sum();
        width.div_ceil(68).max(1)
    };
    let narrow = fit_preview_with(&"a".repeat(120), 3, false, &measure);
    let wide = fit_preview_with(&"あ".repeat(120), 3, false, &measure);
    assert!(narrow.1 < wide.1);
    assert!(wide.2);
}

#[test]
fn the_text_width_accounts_for_the_trailer_and_mark() {
    assert_eq!(ROW_TEXT_BASE_WIDTH, 530.0);
    assert_eq!(row_text_width(0.0, 0.0), 530.0);
    assert_eq!(row_text_width(30.0, 0.0), 500.0);
    assert_eq!(row_text_width(30.0, ROW_MARK_WIDTH), 464.0);
}

#[test]
fn flattening_a_body_keeps_words_apart() {
    assert_eq!(
        flatten_body("  a\n b\tc  ", PREVIEW_PROBE_CHARS),
        ("a b c".to_owned(), false)
    );
}

#[test]
fn flattening_clips_a_body_longer_than_the_probe() {
    let body = "あ".repeat(PREVIEW_PROBE_CHARS + 10);
    let (flat, clipped) = flatten_body(&body, PREVIEW_PROBE_CHARS);
    assert!(clipped);
    assert_eq!(flat.chars().count(), PREVIEW_PROBE_CHARS);
}

#[test]
fn a_clipped_body_is_truncated_even_when_the_probe_fits() {
    let measure = |text: &str| text.chars().count().div_ceil(34).max(1);
    let body = "あ".repeat(40);
    let (preview, lines, truncated) = fit_preview_with(&body, 3, true, &measure);
    assert!(truncated);
    assert!(preview.ends_with('…'));
    assert!(lines <= 3);
}

#[test]
fn a_cursor_is_restored_only_within_eight_hours() {
    let now = 10 * CURSOR_RESTORE_MICROS;
    let fresh = LastCursor {
        id: "a".into(),
        used_at_micros: now - CURSOR_RESTORE_MICROS,
    };
    let stale = LastCursor {
        id: "a".into(),
        used_at_micros: now - CURSOR_RESTORE_MICROS - 1,
    };
    assert!(cursor_is_fresh(&fresh, now));
    assert!(!cursor_is_fresh(&stale, now));
}

#[test]
fn scrolling_only_follows_a_row_that_is_out_of_view() {
    assert_eq!(scroll_target(0.0, 44.0, 0.0, 520.0), None);
    assert_eq!(scroll_target(100.0, 44.0, 200.0, 520.0), Some(100.0));
    assert_eq!(scroll_target(500.0, 44.0, 0.0, 520.0), Some(24.0));
    assert_eq!(scroll_target(600.0, 100.0, 0.0, 520.0), Some(180.0));
}

#[test]
fn the_list_fills_the_space_of_the_removed_status_footer() {
    assert_eq!(HEADER_H + LIST_H + ACTION_BAR_H, PANEL_H);
    assert_eq!(LIST_H, 568.0);
    assert_eq!(ACTION_BAR_H, 48.0);
}

#[test]
fn error_labels_name_the_next_step() {
    assert_eq!(
        error_label("OAuth refresh failed: invalid_grant"),
        "mote connect で再接続"
    );
    assert_eq!(
        error_label("Mote の承認が必要です"),
        "mote connect で再接続"
    );
    assert_eq!(
        error_label("Io(Os { code: 111, kind: ConnectionRefused })"),
        "ノードに接続できません"
    );
    assert_eq!(
        error_label("ノードが保存を確認しませんでした"),
        "操作を保存できませんでした"
    );
    assert_eq!(error_label("unexpected"), "操作できませんでした");
}

#[test]
fn the_top_left_mark_warns_only_for_abnormal_states() {
    let healthy = fixture_model();
    assert!(!indicator_warning(&healthy));

    let mut connecting = fixture_model();
    connecting.status = Status::Connecting;
    assert!(!indicator_warning(&connecting));

    let mut offline = fixture_model();
    offline.status = Status::Offline;
    assert!(indicator_warning(&offline));

    let mut no_credentials = fixture_model();
    no_credentials.status = Status::NoCredentials;
    assert!(indicator_warning(&no_credentials));

    let mut cached = fixture_model();
    cached.from_cache = true;
    assert!(indicator_warning(&cached));

    let mut failed = fixture_model();
    failed.error = Some("操作できませんでした".into());
    assert!(indicator_warning(&failed));

    let mut unsent = fixture_model();
    unsent.pending.push(PendingCapture {
        version: 1,
        content_id: "ab".repeat(32),
        request_id: "cd".repeat(32),
        created_at_micros: now(),
        body: "未送信".into(),
        reply_to: None,
    });
    assert!(indicator_warning(&unsent));
}

#[test]
fn the_status_popover_names_connection_error_and_unsent_count() {
    let mut model = fixture_model();
    let info = status_info(&model);
    assert_eq!(info.connection, "接続済み");
    assert_eq!(info.error, None);
    assert_eq!(info.pending, 0);
    assert!(!info.can_retry);

    model.status = Status::Offline;
    model.from_cache = true;
    model.error = Some("Io(Os { code: 111, kind: ConnectionRefused })".into());
    model.pending.push(PendingCapture {
        version: 1,
        content_id: "ab".repeat(32),
        request_id: "cd".repeat(32),
        created_at_micros: now(),
        body: "未送信".into(),
        reply_to: None,
    });
    let info = status_info(&model);
    assert_eq!(info.connection, "前回の一覧");
    assert_eq!(info.error, Some("ノードに接続できません"));
    assert_eq!(info.pending, 1);
    assert!(info.can_retry);

    model.status = Status::NoCredentials;
    model.from_cache = false;
    model.error = None;
    let info = status_info(&model);
    assert_eq!(info.connection, "未接続");
    assert_eq!(info.error, Some("mote connect で再接続"));
    assert!(info.can_retry);
}

#[test]
fn the_status_badge_stays_consistent_with_unreachable_errors() {
    let mut model = fixture_model();
    model.status = Status::Offline;
    model.from_cache = true;
    model.error = Some("Io(Os { code: 111, kind: ConnectionRefused })".into());
    let info = status_info(&model);
    assert_eq!(info.connection, "前回の一覧");
    assert_eq!(info.badge, "オフライン");
    assert_ne!(info.badge, "接続済み");
    let detail = info.detail.as_ref().expect("the raw error is kept");
    assert_eq!(detail.http_status, None);
    let log = diagnostic_text(&info);
    assert!(log.contains("状態 オフライン"), "{log}");
    assert!(
        log.contains("Io(Os { code: 111, kind: ConnectionRefused })"),
        "{log}"
    );

    model.status = Status::Connected;
    model.from_cache = false;
    let info = status_info(&model);
    assert_eq!(info.badge, "応答なし");
    assert_ne!(info.badge, "接続済み");

    model.status = Status::NoCredentials;
    model.error = None;
    let info = status_info(&model);
    assert_eq!(info.badge, "未接続");
    assert_eq!(info.error, Some("mote connect で再接続"));
}

#[test]
fn the_status_detail_keeps_http_status_attempts_and_the_copy_text() {
    let mut model = fixture_model();
    model.status = Status::Connected;
    model.error = Some("HTTP 500: 保存に失敗しました".into());
    model.error_seq = 3;
    model.error_at = Some(1_766_000_000_000_000);
    model.error_attempts = 5;
    let info = status_info(&model);
    assert_eq!(info.error, Some("操作を保存できませんでした"));
    let detail = info.detail.as_ref().expect("detail");
    assert_eq!(detail.http_status, Some(500));
    assert_eq!(detail.attempts, 5);
    assert_eq!(detail.last_attempt, Some(1_766_000_000_000_000));
    let text = diagnostic_text(&info);
    assert!(text.contains("HTTP 500 · 5回試行"), "{text}");
    assert!(text.contains("最終試行 "), "{text}");
    assert!(text.contains("HTTP 500: 保存に失敗しました"), "{text}");
    assert_eq!(parse_http_status("status 503"), Some(503));
    assert_eq!(parse_http_status("Io(Os { code: 111 })"), None);
}

#[test]
fn the_status_popover_toggles_selectable_detail_and_shows_copy() {
    let mut model = fixture_model();
    model.status = Status::Offline;
    model.error = Some("HTTP 500: 保存に失敗しました".into());
    model.error_seq = 1;
    model.error_at = Some(1_766_000_000_000_000);
    model.error_attempts = 5;
    model.pending.push(PendingCapture {
        version: 1,
        content_id: "ab".repeat(32),
        request_id: "cd".repeat(32),
        created_at_micros: now(),
        body: "未送信".into(),
        reply_to: None,
    });
    let session = Session::test_session(model);
    let ui = UiState::new();
    ui.status_open.set(true);
    let mut harness = Ui::new(move || status_mark(ui, Some(session.clone())));
    harness.handle_event(WindowEvent::Resized {
        size: SizeI::new(640, 680),
        scale: Scale(100),
    });
    harness.update();

    let text = visible_text();
    assert!(text.contains("詳細"), "{text}");
    assert!(text.contains("オフライン"), "{text}");
    assert!(!text.contains("接続済み"), "{text}");
    assert!(!text.contains("HTTP 500 · 5回試行"), "{text}");

    let toggle = find_text_node("詳細").expect("the detail toggle is drawn");
    click_node(&mut harness, toggle);
    let text = visible_text();
    assert!(text.contains("HTTP 500 · 5回試行"), "{text}");
    assert!(text.contains("HTTP 500: 保存に失敗しました"), "{text}");
    let raw = find_text_node("HTTP 500: 保存に失敗しました").expect("the raw error is drawn");
    assert_eq!(
        with_doc(|document| document.nodes[raw].computed.user_select),
        UserSelect::Text,
        "the detail body is selectable"
    );
    let copy_icon = find_text_node(&icons::CONTENT_COPY.ch.to_string())
        .expect("the copy button is drawn beside the expanded detail");
    let copy_button = with_doc(|document| {
        let mut node = copy_icon;
        while document.nodes[node].listeners.click.is_none() {
            node = document.nodes[node]
                .parent
                .expect("the copy glyph sits in a button");
        }
        node
    });
    assert!(copy_button != toggle, "the copy button is its own action");
}

fn find_text_node(wanted: &str) -> Option<NodeId> {
    with_doc(|document| {
        let mut stack: Vec<NodeId> = document.root.into_iter().collect();
        while let Some(id) = stack.pop() {
            if let NodeKind::Text(text) = &document.nodes[id].kind
                && text.text == wanted
            {
                return Some(id);
            }
            stack.extend(document.nodes[id].children.iter().copied());
        }
        None
    })
}

fn visible_text() -> String {
    fn collect(document: &Document, id: NodeId, out: &mut String) {
        let Some(node) = document.get(id) else {
            return;
        };
        if !node.visible {
            return;
        }
        if let NodeKind::Text(text) = &node.kind
            && !text.text.trim().is_empty()
        {
            out.push_str(&text.text);
            out.push('\n');
        }
        for &child in &node.children {
            collect(document, child, out);
        }
    }
    with_doc(|document| {
        let mut out = String::new();
        if let Some(root) = document.root {
            collect(document, root, &mut out);
        }
        out
    })
}

fn click_node(ui: &mut Ui, id: NodeId) {
    let point = with_doc(|document| {
        let rect = document.window_rect(id).expect("node laid out");
        PointF::new(
            rect.x as f32 + rect.width as f32 / 2.0,
            rect.y as f32 + rect.height as f32 / 2.0,
        )
    });
    for pressed in [true, false] {
        ui.handle_event(WindowEvent::PointerButton {
            position: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
            time: 0,
        });
    }
    ui.update();
}

#[test]
fn a_new_error_or_wiki_result_shows_once_and_repeats_only_when_new() {
    let mut model = fixture_model();
    let mut seen = SeenNotices::current(&model);
    assert_eq!(take_notice(&mut seen, &model), None);

    model.error = Some("操作できませんでした".into());
    model.error_seq += 1;
    assert_eq!(
        take_notice(&mut seen, &model),
        Some(ToastMessage {
            text: "操作できませんでした".into(),
            warning: true,
        })
    );
    assert_eq!(take_notice(&mut seen, &model), None);

    // The same message from a new failure still gets its own toast.
    model.error_seq += 1;
    assert_eq!(
        take_notice(&mut seen, &model),
        Some(ToastMessage {
            text: "操作できませんでした".into(),
            warning: true,
        })
    );
    assert_eq!(take_notice(&mut seen, &model), None);

    model.wiki_message = Some("Wiki に送りました".into());
    model.wiki_message_seq += 1;
    assert_eq!(
        take_notice(&mut seen, &model),
        Some(ToastMessage {
            text: "Wiki に送りました".into(),
            warning: false,
        })
    );
    assert_eq!(take_notice(&mut seen, &model), None);
}

#[test]
fn a_toast_waits_then_clears_when_its_deadline_passes() {
    let now = Instant::now();
    assert_eq!(toast_step(None, now), ToastStep::Idle);
    let deadline = now + TOAST_DURATION;
    assert_eq!(
        toast_step(Some(deadline), now),
        ToastStep::Wait(TOAST_DURATION)
    );
    assert_eq!(
        toast_step(Some(deadline), deadline + Duration::from_millis(1)),
        ToastStep::Clear
    );
}

#[test]
fn grouped_adds_thousands_separators() {
    assert_eq!(grouped(2340), "2,340");
    assert_eq!(grouped(248), "248");
    assert_eq!(grouped(0), "0");
}

#[test]
fn views_stay_separate_and_the_pin_filter_narrows_them() {
    let now = now();
    let mut model = fixture_model();
    model.captures[0].archived = true;
    model.captures[0].pinned = true;
    model.captures[1].snoozed_until_micros = Some(now + 3_600_000_000);
    model.captures[1].pinned = true;
    model.captures[2].snoozed_until_micros = Some(now + 7_200_000_000);
    let inbox = ListFilter::inbox();
    let snoozed = ListFilter {
        view: ArchiveView::Snoozed,
        pinned: false,
    };
    let archived = ListFilter {
        view: ArchiveView::Archived,
        pinned: false,
    };
    let pinned_inbox = ListFilter {
        pinned: true,
        ..inbox
    };
    let pinned_archived = ListFilter {
        pinned: true,
        ..archived
    };

    assert!(
        filtered_entries(&model, "", inbox, now)
            .iter()
            .all(|entry| matches!(
                entry.kind,
                EntryKind::Capture(capture)
                    if !capture.archived && !capture.is_snoozed(now)
            ))
    );
    assert!(
        filtered_entries(&model, "", snoozed, now)
            .iter()
            .all(|entry| matches!(
                entry.kind,
                EntryKind::Capture(capture) if capture.is_snoozed(now)
            ))
    );
    assert_eq!(filtered_entries(&model, "", snoozed, now).len(), 2);
    assert!(
        filtered_entries(&model, "", archived, now)
            .iter()
            .all(|entry| matches!(entry.kind, EntryKind::Capture(capture) if capture.archived))
    );
    assert!(!filtered_entries(&model, "", archived, now).is_empty());
    assert!(
        filtered_entries(&model, "", pinned_inbox, now)
            .iter()
            .all(|entry| matches!(
                entry.kind,
                EntryKind::Capture(capture) if capture.pinned && !capture.archived
            ))
    );
    assert_eq!(filtered_entries(&model, "", pinned_archived, now).len(), 1);

    // Snoozed keeps the nearest deadline at the bottom.
    let snoozed = filtered_entries(&model, "", snoozed, now);
    assert_eq!(snoozed.first().unwrap().micros, now + 7_200_000_000);
    assert_eq!(snoozed.last().unwrap().micros, now + 3_600_000_000);
}

#[test]
fn an_expired_snooze_returns_to_the_inbox_at_its_deadline() {
    let now = now();
    let mut model = fixture_model();
    let deadline = now - 60_000_000;
    model.captures[0].snoozed_until_micros = Some(deadline);
    let entries = filtered_entries(&model, "", ListFilter::inbox(), now);
    let returned = entries
        .iter()
        .find(|entry| matches!(entry.kind, EntryKind::Capture(capture) if capture.id == model.captures[0].id))
        .expect("the returned capture is back in the inbox");
    assert_eq!(returned.micros, deadline);
}

#[test]
fn search_results_use_node_order_and_the_current_filter() {
    let now = now();
    let mut model = fixture_model();
    let older = model.captures[1].id.clone();
    let newer = model.captures[0].id.clone();
    model.search = session::SearchState {
        query: "mote".into(),
        ids: vec![older.clone(), newer.clone()],
        loading: false,
        failed: false,
    };
    let entries = filtered_entries(&model, " mote ", ListFilter::inbox(), now);
    assert_eq!(
        entries
            .iter()
            .filter_map(|entry| match entry.kind {
                EntryKind::Capture(capture) => Some(capture.id.as_str()),
                EntryKind::Pending => None,
            })
            .collect::<Vec<_>>(),
        vec![older.as_str(), newer.as_str()]
    );
    model.search.loading = true;
    assert!(filtered_entries(&model, "mote", ListFilter::inbox(), now).is_empty());
    model.search.loading = false;
    model.search.failed = true;
    assert!(filtered_entries(&model, "mote", ListFilter::inbox(), now).is_empty());
    model.search.failed = false;
    assert!(filtered_entries(&model, "different", ListFilter::inbox(), now).is_empty());
}

#[test]
fn pending_captures_only_show_in_the_unfiltered_inbox() {
    assert!(ListFilter::inbox().keeps_pending());
    assert!(
        !ListFilter {
            view: ArchiveView::Snoozed,
            pinned: false
        }
        .keeps_pending()
    );
    assert!(
        !ListFilter {
            view: ArchiveView::Archived,
            pinned: false
        }
        .keeps_pending()
    );
    assert!(
        !ListFilter {
            view: ArchiveView::Inbox,
            pinned: true
        }
        .keeps_pending()
    );
}

#[test]
fn filter_labels_name_the_view_and_the_pin() {
    assert_eq!(ListFilter::inbox().label(), "Inbox");
    assert_eq!(
        ListFilter {
            view: ArchiveView::Snoozed,
            pinned: false
        }
        .label(),
        "Snoozed"
    );
    assert_eq!(
        ListFilter {
            view: ArchiveView::Archived,
            pinned: true
        }
        .label(),
        "Archived・Pinned"
    );
}

#[test]
fn snapshot_filters_cover_each_view_and_the_pin() {
    assert_eq!(snapshot_filter("snoozed").view, ArchiveView::Snoozed);
    assert_eq!(snapshot_filter("archived").view, ArchiveView::Archived);
    assert_eq!(snapshot_filter("pinned").view, ArchiveView::Inbox);
    assert!(snapshot_filter("pinned").pinned);
    assert_eq!(snapshot_filter("snoozed-pinned").view, ArchiveView::Snoozed);
    assert!(snapshot_filter("snoozed-pinned").pinned);
    assert_eq!(
        snapshot_filter("archived-pinned").view,
        ArchiveView::Archived
    );
    assert!(snapshot_filter("archived-pinned").pinned);
}

#[test]
fn snooze_input_requires_a_future_local_time() {
    assert!(parse_snooze_until("2999-01-01 09:00", now()).is_ok());
    assert_eq!(
        parse_snooze_until("2000-01-01 09:00", now()),
        Err("未来の日時を指定")
    );
    assert!(parse_snooze_until("tomorrow", now()).is_err());
    let presets = snooze_presets(now());
    assert_eq!(presets.len(), 4);
    assert!(presets.iter().all(|preset| preset.at > now()));
    let today = local_at(now()).date();
    let offset = |preset: &SnoozePreset| (local_at(preset.at).date() - today).whole_days();
    assert_eq!(
        presets.iter().map(offset).collect::<Vec<_>>(),
        vec![1, 3, 7, 14]
    );
    assert!(presets.iter().all(|preset| hhmm(preset.at) == "09:00"));
}

#[test]
fn a_draft_lives_until_it_is_sent_or_erased() {
    let mut drafts = Drafts::default();
    drafts.record(None, "書きかけ");
    assert_eq!(drafts.capture_body(), "書きかけ");
    assert_eq!(drafts.resume(), Some(DraftResume::Capture));
    drafts.clear(None);
    assert!(drafts.is_empty());
    assert_eq!(drafts.resume(), None);
    drafts.record(None, "  \n ");
    assert!(drafts.is_empty());
}

#[test]
fn a_resume_marker_needs_the_text_it_points_at() {
    let mut drafts = Drafts::default();
    drafts.set_resume(Some(DraftResume::Capture));
    assert_eq!(drafts.resume(), None);
    drafts.record(None, "続き");
    assert_eq!(drafts.resume(), Some(DraftResume::Capture));
    let reply_to = "ef".repeat(32);
    drafts.set_resume(Some(DraftResume::Reply {
        reply_to: reply_to.clone(),
    }));
    assert_eq!(drafts.resume(), None);
    drafts.record(Some(&reply_to), "返信の続き");
    assert_eq!(
        drafts.resume(),
        Some(DraftResume::Reply {
            reply_to: reply_to.clone()
        })
    );
}

#[test]
fn capture_and_reply_drafts_do_not_overwrite_each_other() {
    let mut drafts = Drafts::default();
    let reply_to = "ab".repeat(32);
    drafts.record(None, "本体");
    assert_eq!(drafts.resume(), Some(DraftResume::Capture));
    drafts.record(Some(&reply_to), "返信");
    assert_eq!(
        drafts.resume(),
        Some(DraftResume::Reply {
            reply_to: reply_to.clone()
        })
    );
    assert_eq!(drafts.capture_body(), "本体");
    assert_eq!(drafts.reply_body(&reply_to), "返信");
    drafts.clear(Some(&reply_to));
    assert_eq!(drafts.capture_body(), "本体");
    assert!(drafts.reply_body(&reply_to).is_empty());
    assert_eq!(drafts.resume(), None);
}

#[test]
fn a_reply_draft_belongs_to_the_capture_it_answers() {
    let mut drafts = Drafts::default();
    let first = "aa".repeat(32);
    let second = "bb".repeat(32);
    drafts.record(Some(&first), "一つ目への返信");
    drafts.record(Some(&second), "二つ目への返信");
    assert_eq!(drafts.reply_body(&first), "一つ目への返信");
    assert_eq!(drafts.reply_body(&second), "二つ目への返信");
    drafts.clear(Some(&second));
    assert_eq!(drafts.reply_body(&first), "一つ目への返信");
    assert_eq!(drafts.reply_body(&second), "");
    assert_eq!(drafts.resume(), None);
}

#[test]
fn a_draft_file_round_trips_and_drops_stale_entries() {
    let reply_to = "cd".repeat(32);
    let file = DraftFile {
        version: DRAFT_VERSION,
        capture: "続き".into(),
        replies: vec![
            ReplyDraft {
                reply_to: reply_to.clone(),
                body: "返信の続き".into(),
            },
            ReplyDraft {
                reply_to: "not an id".into(),
                body: "残骸".into(),
            },
            ReplyDraft {
                reply_to: reply_to.clone(),
                body: "新しい返信の続き".into(),
            },
        ],
        resume: Some(DraftResume::Reply {
            reply_to: reply_to.clone(),
        }),
    };
    let bytes = serde_json::to_vec(&file).expect("the draft file");
    let decoded = serde_json::from_slice::<DraftFile>(&bytes).expect("the draft file");
    let mut drafts = Drafts {
        capture: decoded.capture,
        replies: decoded.replies,
        resume: decoded.resume,
    };
    drafts.normalize();
    assert_eq!(drafts.capture_body(), "続き");
    assert_eq!(drafts.reply_body(&reply_to), "新しい返信の続き");
    assert_eq!(drafts.replies.len(), 1);
    assert_eq!(
        drafts.resume(),
        Some(DraftResume::Reply {
            reply_to: reply_to.clone()
        })
    );

    let mut stale = Drafts {
        capture: "  ".into(),
        replies: vec![ReplyDraft {
            reply_to: "not an id".into(),
            body: "残骸".into(),
        }],
        resume: Some(DraftResume::Capture),
    };
    stale.normalize();
    assert!(stale.is_empty());
    assert_eq!(stale.resume(), None);
}

// ---------------------------------------------------------------------------
// IPC (AU-23)
// ---------------------------------------------------------------------------

/// A listening socket in a fresh path, so these tests do not touch the daemon
/// of the running desktop.
fn test_listener() -> (UnixListener, PathBuf) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut path = std::env::temp_dir();
    path.push(format!(
        "mote-hud-test-{}-{}.sock",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("a test listener");
    (listener, path)
}

fn serve_into_channel(listener: UnixListener) -> std::sync::mpsc::Receiver<Message> {
    let (dispatch, messages) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        serve(listener, move |message| {
            let _ = dispatch.send(message);
        });
    });
    messages
}

#[test]
fn a_client_that_never_sends_a_newline_does_not_hold_up_others() {
    let (listener, path) = test_listener();
    let messages = serve_into_channel(listener);

    // A client that connects and then says nothing at all.
    let _quiet = UnixStream::connect(&path).expect("a silent connection");

    let mut command = UnixStream::connect(&path).expect("a second connection");
    command.write_all(b"toggle\n").expect("the command");

    match messages.recv_timeout(Duration::from_secs(2)) {
        Ok(message) => assert!(matches!(message, Message::Toggle), "unexpected {message:?}"),
        Err(error) => panic!("the second client was held up: {error}"),
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_oversized_request_is_capped_and_ignored() {
    let (listener, path) = test_listener();
    let messages = serve_into_channel(listener);

    // More than the limit, and no newline: the handler must stop reading and
    // release the connection instead of growing the buffer forever.
    let mut flood = UnixStream::connect(&path).expect("a connection");
    let junk = vec![b'a'; (MAX_REQUEST_BYTES + 4096) as usize];
    flood.write_all(&junk).expect("the oversized request");

    let mut command = UnixStream::connect(&path).expect("a second connection");
    command.write_all(b"toggle\n").expect("the command");

    match messages.recv_timeout(Duration::from_secs(2)) {
        Ok(message) => assert!(matches!(message, Message::Toggle), "unexpected {message:?}"),
        Err(error) => panic!("no command arrived after the oversized request: {error}"),
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn connections_over_the_limit_are_closed_without_reading() {
    let (listener, path) = test_listener();
    let (messages, receiver) = std::sync::mpsc::channel();
    // A gate that keeps every handler alive, so the connection slots stay
    // occupied for as long as this test needs them.
    let release = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let gate = release.clone();
    std::thread::spawn(move || {
        serve(listener, move |message| {
            let _ = messages.send(message);
            let (lock, condvar) = &*gate;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = condvar.wait(released).unwrap();
            }
        });
    });

    // Fill every slot with a client that has sent a complete command.
    let mut held = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        let mut stream = UnixStream::connect(&path).expect("a connection");
        stream.write_all(b"close\n").expect("the command");
        held.push(stream);
    }
    for _ in 0..MAX_CONNECTIONS {
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(2)),
            Ok(Message::Close)
        ));
    }

    // The connection past the limit is closed without being read: its command
    // never arrives, and the handlers already running are not disturbed.
    let mut over = UnixStream::connect(&path).expect("a connection");
    let _ = over.write_all(b"toggle\n");
    assert!(
        receiver.recv_timeout(Duration::from_millis(300)).is_err(),
        "a connection past the limit was served"
    );

    // Ending the handlers releases the slots again.
    *release.0.lock().unwrap() = true;
    release.1.notify_all();

    let mut command = UnixStream::connect(&path).expect("a connection");
    command.write_all(b"toggle\n").expect("the command");
    match receiver.recv_timeout(Duration::from_secs(2)) {
        Ok(message) => assert!(matches!(message, Message::Toggle), "unexpected {message:?}"),
        Err(error) => panic!("the slot was not released: {error}"),
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn ping_is_answered_on_the_connection_thread() {
    let (server, mut client) = UnixStream::pair().expect("a socket pair");
    std::thread::spawn(move || handle_connection(server, &|_message: Message| {}));
    client.write_all(b"ping\n").expect("the ping");
    let mut response = String::new();
    BufReader::new(&mut client)
        .read_line(&mut response)
        .expect("the answer");
    assert_eq!(response.trim(), "pong");
}
