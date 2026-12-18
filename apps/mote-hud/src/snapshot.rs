use super::*;

pub(super) fn snapshot(out: &str, filter: ListFilter) {
    let scale = 1.5;
    let width = (SURFACE_W as f64 * scale) as u32;
    let height = (SURFACE_H as f64 * scale) as u32;
    let ui = UiState::new();
    ui.filter.set(filter);
    let mut model = snapshot_model(filter);
    if let Some(base) = model.captures.first().cloned() {
        let mut capture = base;
        capture.id = "ab".repeat(32);
        capture.body =
            "設計メモ: https://example.org/mote-hud と https://example.org/second を確認する。"
                .into();
        capture.created_at_micros = capture.created_at_micros.map(|micros| micros + 60_000_000);
        model.captures.insert(0, capture);
    }
    let preview_url = "https://example.org/mote-hud";
    seed_preview(
        preview_url,
        Some(LinkPreview {
            url: preview_url.into(),
            title: Some("Mote HUD の設計メモ".into()),
            description: Some("URL プレビューカードと本文中のリンク表示".into()),
            image: None,
        }),
    );
    anti_webui::app::headless::render_png(out, width, height, scale, || {
        surface(static_panel(&model, ui))
    })
    .expect("the snapshot");
    println!("wrote {out} ({width}x{height})");
}

pub(super) fn snapshot_model(filter: ListFilter) -> Model {
    let mut model = fixture_model();
    if filter.view == ArchiveView::Snoozed {
        let now = now();
        let mut deadline = now + 2 * 3_600_000_000;
        for capture in model
            .captures
            .iter_mut()
            .filter(|capture| !capture.archived)
            .take(2)
        {
            capture.snoozed_until_micros = Some(deadline);
            deadline += 3_600_000_000;
        }
    }
    model
}

pub(super) fn snapshot_filter(value: &str) -> ListFilter {
    match value {
        "snoozed" => ListFilter {
            view: ArchiveView::Snoozed,
            pinned: false,
        },
        "archived" => ListFilter {
            view: ArchiveView::Archived,
            pinned: false,
        },
        "pinned" => ListFilter {
            view: ArchiveView::Inbox,
            pinned: true,
        },
        "snoozed-pinned" => ListFilter {
            view: ArchiveView::Snoozed,
            pinned: true,
        },
        "archived-pinned" => ListFilter {
            view: ArchiveView::Archived,
            pinned: true,
        },
        _ => ListFilter::inbox(),
    }
}
