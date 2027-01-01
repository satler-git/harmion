//! The `Ctrl+K` → 「設定」 modal (design.md §4.3 / settings.elyx).
//!
//! Settings live on standalone `harmion-settings` Contents and are resolved by
//! the server. The modal keeps only transient UI state; every change is saved
//! immediately and the modal has no save button.

use super::*;
use crate::folio::{FolioState, focused_editor_in_preedit, focused_text_input};
use crate::folio_theme::*;
use harmion_wiki_core::harmion_settings::{
    FOLIO_DAILY_TEMPLATE, FOLIO_HOME_SORT, FOLIO_NEW_PAGE_TEMPLATE, HARMION_DAY_START,
    HARMION_TIMEZONE, ResolvedSettings,
};

const PANEL_WIDTH: f32 = 640.0;
const PANEL_TOP: f32 = 180.0;
const SELECT_WIDTH: f32 = 260.0;
const SELECT_HEIGHT: f32 = 32.0;
const ROW_HEIGHT: f32 = 36.0;
const PICKER_ITEM_HEIGHT: f32 = 30.0;
const PICKER_MAX_HEIGHT: f32 = PICKER_ITEM_HEIGHT * 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemplateField {
    Daily,
    NewPage,
}

impl TemplateField {
    fn setting_key(self) -> &'static str {
        match self {
            Self::Daily => FOLIO_DAILY_TEMPLATE,
            Self::NewPage => FOLIO_NEW_PAGE_TEMPLATE,
        }
    }

    fn item_label(self) -> &'static str {
        match self {
            Self::Daily => "デイリー",
            Self::NewPage => "新規ページ",
        }
    }

    fn access_label(self) -> &'static str {
        match self {
            Self::Daily => "デイリーのテンプレート",
            Self::NewPage => "新規ページのテンプレート",
        }
    }

    fn field_ref(self, ui: &SettingsUi) -> NodeRef {
        match self {
            Self::Daily => ui.daily_select,
            Self::NewPage => ui.new_page_select,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsTextField {
    Timezone,
    DayStart,
}

impl SettingsTextField {
    fn key(self) -> &'static str {
        match self {
            Self::Timezone => HARMION_TIMEZONE,
            Self::DayStart => HARMION_DAY_START,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Timezone => "タイムゾーン",
            Self::DayStart => "デイリーの開始時刻",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Timezone => "Asia/Tokyo",
            Self::DayStart => "00:00",
        }
    }
}

/// Transient UI state of the settings modal for one window.
#[derive(Clone)]
pub(crate) struct SettingsUi {
    pub(crate) open: Signal<bool>,
    pub(crate) overlay: NodeRef,
    pub(crate) picker: Signal<Option<TemplateField>>,
    /// Window-logical anchor (left, top) of the open template menu.
    pub(crate) menu_anchor: Signal<Option<(f32, f32)>>,
    pub(crate) error: Signal<Option<String>>,
    pub(crate) timezone_draft: Signal<String>,
    pub(crate) day_start_draft: Signal<String>,
    pub(crate) timezone_input: NodeRef,
    pub(crate) day_start_input: NodeRef,
    pub(crate) daily_select: NodeRef,
    pub(crate) new_page_select: NodeRef,
}

impl SettingsUi {
    pub(crate) fn new(resolved: ResolvedSettings) -> Self {
        let ui = Self {
            open: signal(false),
            overlay: node_ref(),
            picker: signal(None),
            menu_anchor: signal(None),
            error: signal(None),
            timezone_draft: signal(String::new()),
            day_start_draft: signal(String::new()),
            timezone_input: node_ref(),
            day_start_input: node_ref(),
            daily_select: node_ref(),
            new_page_select: node_ref(),
        };
        ui.sync_drafts(&resolved);
        ui
    }

    pub(crate) fn sync_drafts(&self, resolved: &ResolvedSettings) {
        self.timezone_draft
            .set(resolved.timezone.clone().unwrap_or_default());
        self.day_start_draft.set(
            resolved
                .day_start
                .map(|day_start| day_start.format())
                .unwrap_or_default(),
        );
    }

    pub(crate) fn close_picker(&self) {
        if self.picker.get_untracked().is_some() {
            self.picker.set(None);
        }
        if self.menu_anchor.get_untracked().is_some() {
            self.menu_anchor.set(None);
        }
    }
}

fn open_picker(state: &FolioState, field: TemplateField) {
    let reference = field.field_ref(&state.settings);
    let anchor = reference
        .logical_rect()
        .map(|rect| {
            (
                rect.x + rect.width - SELECT_WIDTH,
                rect.y + rect.height + 4.0,
            )
        })
        .unwrap_or((0.0, 0.0));
    state.settings.error.set(None);
    state.settings.menu_anchor.set(Some(anchor));
    state.settings.picker.set(Some(field));
}

fn select_template(state: &FolioState, field: TemplateField, value: Option<&str>) {
    let key = field.setting_key();
    let result = if state.settings_value(key).as_deref() == value {
        Ok(())
    } else {
        state.update_setting(key, value)
    };
    state.settings.close_picker();
    match result {
        Ok(()) => state.settings.error.set(None),
        Err(message) => state.settings.error.set(Some(message)),
    }
}

fn current_template_label(state: &FolioState, field: TemplateField) -> (Option<String>, String) {
    let current = state.settings_value(field.setting_key());
    let templates = state.settings_template_options();
    let label = current
        .as_deref()
        .and_then(|id| {
            templates
                .iter()
                .find(|(template_id, _)| template_id == id)
                .map(|(_, title)| title.clone())
        })
        // Keep a saved value visible while its template Content is still being
        // loaded instead of falling back to "なし" for a real setting.
        .or_else(|| current.clone())
        .unwrap_or_else(|| "なし".to_owned());
    (current, label)
}

fn commit_text_setting(state: &FolioState, field: SettingsTextField) {
    let draft = match field {
        SettingsTextField::Timezone => state.settings.timezone_draft.get_untracked(),
        SettingsTextField::DayStart => state.settings.day_start_draft.get_untracked(),
    };
    let trimmed = draft.trim();
    let value = (!trimmed.is_empty()).then_some(trimmed);
    match state.update_setting(field.key(), value) {
        Ok(()) => {
            state.settings.sync_drafts(&state.resolved_settings());
            state.settings.error.set(None);
        }
        Err(message) => state.settings.error.set(Some(message)),
    }
}

fn setting_text_input(state: &FolioState, field: SettingsTextField) -> View {
    let draft = match field {
        SettingsTextField::Timezone => state.settings.timezone_draft,
        SettingsTextField::DayStart => state.settings.day_start_draft,
    };
    let node = match field {
        SettingsTextField::Timezone => state.settings.timezone_input,
        SettingsTextField::DayStart => state.settings.day_start_input,
    };
    let input_state = state.clone();
    let key_state = state.clone();
    text_input()
        .value(draft)
        .node_ref(node)
        .select_text()
        .w(SELECT_WIDTH)
        .h(SELECT_HEIGHT)
        .px(10.0_f32)
        .flex_none()
        .bg(BG)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .rounded(6.0_f32)
        .font_family(sans())
        .text_size(TYPE_SMALL)
        .text_color(TEXT)
        .caret_color(CARET)
        .placeholder(field.placeholder())
        .on_input(move |text| {
            match field {
                SettingsTextField::Timezone => {
                    input_state.settings.timezone_draft.set(text.to_owned())
                }
                SettingsTextField::DayStart => {
                    input_state.settings.day_start_draft.set(text.to_owned())
                }
            };
        })
        .on_key_down(move |event| {
            if focused_editor_in_preedit() {
                return;
            }
            if event.key == Key::Named(NamedKey::Enter) {
                event.prevent_default();
                event.stop_propagation();
                commit_text_setting(&key_state, field);
            } else if event.key == Key::Named(NamedKey::Escape) {
                event.prevent_default();
                event.stop_propagation();
                key_state.close_settings();
            }
        })
        .into_view()
}

fn template_select(state: &FolioState, field: TemplateField) -> Div {
    let reference = field.field_ref(&state.settings);
    let click_state = state.clone();
    let key_click_state = state.clone();
    let key_state = state.clone();
    let access_label = field.access_label();
    let field_id = field;
    let label_state = state.clone();
    let label_view = dyn_view(move || {
        let (current, label) = current_template_label(&label_state, field);
        text(label)
            .font_family(sans())
            .text_size(TYPE_SMALL)
            .text_color(if current.is_some() { TEXT } else { TEXT_MUTED })
            .whitespace_nowrap()
            .into_view()
    });
    div()
        .relative()
        .w(SELECT_WIDTH)
        .h(SELECT_HEIGHT)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(8.0_f32)
        .px(10.0_f32)
        .rounded(6.0_f32)
        .bg(BG)
        .node_ref(reference)
        .focusable()
        .cursor(CursorIcon::Pointer)
        .access(move |access| access.role(Role::Button).label(access_label))
        .dyn_style(move |style| {
            if key_state.settings.picker.get() == Some(field_id) {
                style.border(1.0_f32).border_color(ACCENT)
            } else {
                style.border(1.0_f32).border_color(CONTROL_BORDER)
            }
        })
        .on_click(move |event| {
            event.stop_propagation();
            open_picker(&click_state, field);
        })
        .on_key_down(move |event| {
            if event.is_default_prevented() {
                return;
            }
            if event.key == Key::Named(NamedKey::Enter) || event.key == Key::Named(NamedKey::Space)
            {
                event.prevent_default();
                event.stop_propagation();
                open_picker(&key_click_state, field);
            }
        })
        .child(label_view)
        .child(icon(icons::EXPAND_MORE, 14.0_f32).text_color(TEXT_FAINT))
}

fn template_menu(state: &FolioState, window_width: Signal<f32>) -> View {
    let Some(field) = state.settings.picker.get() else {
        return div().into_view();
    };
    let Some((anchor_x, anchor_y)) = state.settings.menu_anchor.get() else {
        return div().into_view();
    };
    let width = window_width.get();
    let left = if width > 0.0 {
        anchor_x.clamp(12.0_f32, (width - SELECT_WIDTH - 12.0_f32).max(12.0_f32))
    } else {
        anchor_x
    };
    let templates = state.settings_template_options();
    let current = state.settings_value(field.setting_key());
    let none_selected = current.is_none();
    let none_click = state.clone();
    let none_field = field;
    let mut none_row = div()
        .w_full()
        .h(PICKER_ITEM_HEIGHT)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(8.0_f32)
        .px(10.0_f32)
        .rounded(6.0_f32)
        .cursor(CursorIcon::Pointer)
        .access(|access| access.role(Role::Button).label("なし"))
        .on_click(move |event| {
            event.stop_propagation();
            select_template(&none_click, none_field, None);
        })
        .child(
            text("なし")
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(TEXT)
                .whitespace_nowrap(),
        );
    if none_selected {
        none_row = none_row
            .bg(SURFACE_HOVER)
            .child(icon(icons::CHECK, 14.0_f32).text_color(ACCENT));
    }
    let mut items = div().w_full().flex().flex_col().child(none_row);
    if !templates.is_empty() {
        items = items.child(div().w_full().h(1.0_f32).flex_none().bg(HAIRLINE));
    }
    for (id, title) in templates {
        let selected = current.as_deref() == Some(id.as_str());
        let click_state = state.clone();
        let click_field = field;
        let click_id = id.clone();
        let mut row = div()
            .w_full()
            .h(PICKER_ITEM_HEIGHT)
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(8.0_f32)
            .px(10.0_f32)
            .rounded(6.0_f32)
            .cursor(CursorIcon::Pointer)
            .access({
                let title = title.clone();
                move |access| access.role(Role::Button).label(title.clone())
            })
            .hover(|style| style.bg(SURFACE_HOVER))
            .on_click(move |event| {
                event.stop_propagation();
                select_template(&click_state, click_field, Some(click_id.as_str()));
            })
            .child(
                text(title)
                    .font_family(sans())
                    .text_size(TYPE_SMALL)
                    .text_color(TEXT)
                    .whitespace_nowrap(),
            );
        if selected {
            row = row
                .bg(SURFACE_HOVER)
                .child(icon(icons::CHECK, 14.0_f32).text_color(ACCENT));
        }
        items = items.child(row);
    }
    let scroll = div()
        .w_full()
        .flex()
        .flex_col()
        .max_h(PICKER_MAX_HEIGHT)
        .overflow_y_scroll()
        .scrollbar_color(Color::TRANSPARENT)
        .child(items);
    div()
        .absolute()
        .left(left)
        .top(anchor_y)
        .z_index(80)
        .w(SELECT_WIDTH)
        .flex()
        .flex_col()
        .bg(ELEVATED)
        .border(1.0_f32)
        .border_color(HAIRLINE_STRONG)
        .rounded(8.0_f32)
        .shadow(BoxShadow {
            offset_x: 0.0_f32,
            offset_y: 12.0_f32,
            blur: 32.0_f32,
            spread: 0.0_f32,
            color: Color::from_rgba(0x000000a0),
            inset: false,
        })
        .overflow_clip()
        .p(4.0_f32)
        .on_click(|event| event.stop_propagation())
        .child(scroll)
        .into_view()
}

fn home_sort_control(state: &FolioState) -> Div {
    let mut segment = div()
        .h(32.0_f32)
        .p(2.0_f32)
        .flex()
        .flex_row()
        .items_center()
        .gap(2.0_f32)
        .bg(BG)
        .border(1.0_f32)
        .border_color(CONTROL_BORDER)
        .rounded(6.0_f32);
    const OPTIONS: [(&str, &str, f32); 4] = [
        ("updated", "更新の新しい順", 104.0),
        ("frecency", "よく開く順", 80.0),
        ("linked", "リンクが多い順", 104.0),
        ("orphan", "孤立ページ", 80.0),
    ];
    for (value, label, width) in OPTIONS {
        let click_state = state.clone();
        let click_value = value;
        let style_state = state.clone();
        let style_value = value;
        let text_state = state.clone();
        let key_state = state.clone();
        let key_value = value;
        let button = div()
            .w(width)
            .h(26.0_f32)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(5.0_f32)
            .cursor(CursorIcon::Pointer)
            .focusable()
            .access(move |access| access.role(Role::Button).label(label))
            .dyn_style(move |style| {
                if style_state.settings_home_sort_value() == style_value {
                    style.bg(SURFACE_HOVER)
                } else {
                    style.bg(Color::TRANSPARENT)
                }
            })
            .hover(|style| style.bg(SURFACE_HOVER))
            .on_click(move |event| {
                event.stop_propagation();
                click_state.settings.close_picker();
                let result = if click_state.settings_value(FOLIO_HOME_SORT).as_deref()
                    == Some(click_value)
                {
                    Ok(())
                } else {
                    click_state.update_setting(FOLIO_HOME_SORT, Some(click_value))
                };
                match result {
                    Ok(()) => click_state.settings.error.set(None),
                    Err(message) => click_state.settings.error.set(Some(message)),
                }
            })
            .on_key_down(move |event| {
                if event.is_default_prevented() {
                    return;
                }
                if event.key == Key::Named(NamedKey::Enter)
                    || event.key == Key::Named(NamedKey::Space)
                {
                    event.prevent_default();
                    event.stop_propagation();
                    key_state.settings.close_picker();
                    let result = if key_state.settings_value(FOLIO_HOME_SORT).as_deref()
                        == Some(key_value)
                    {
                        Ok(())
                    } else {
                        key_state.update_setting(FOLIO_HOME_SORT, Some(key_value))
                    };
                    match result {
                        Ok(()) => key_state.settings.error.set(None),
                        Err(message) => key_state.settings.error.set(Some(message)),
                    }
                }
            })
            .child(
                text(label)
                    .font_family(sans())
                    .text_size(TYPE_CAPTION)
                    .dyn_style(move |style| {
                        style.text_color(if text_state.settings_home_sort_value() == style_value {
                            TEXT
                        } else {
                            TEXT_MUTED
                        })
                    })
                    .text_color(TEXT_MUTED)
                    .whitespace_nowrap(),
            );
        segment = segment.child(button);
    }
    segment
}

fn setting_row(label: &'static str, control: impl IntoView) -> Div {
    div()
        .w_full()
        .h(ROW_HEIGHT)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(12.0_f32)
        .child(
            text(label)
                .font_family(sans())
                .text_size(TYPE_SMALL)
                .text_color(TEXT)
                .whitespace_nowrap(),
        )
        .child(control)
}

fn section_label(label: &'static str) -> Div {
    div().w_full().flex_none().child(
        text(label)
            .font_family(sans())
            .text_size(TYPE_SMALL)
            .text_color(TEXT_MUTED)
            .whitespace_nowrap(),
    )
}

/// Renders the settings modal when open.
pub(crate) fn settings_view(
    state: &FolioState,
    window_height: Signal<f32>,
    window_width: Signal<f32>,
) -> View {
    if !state.settings.open.get() {
        return div().into_view();
    }
    let overlay_ref = state.settings.overlay;
    let close_state = state.clone();
    let click_state = state.clone();
    let picker_click_state = state.clone();
    let key_state = state.clone();
    let window = window_height.get();
    let max_panel_height = if window > 0.0 {
        (window - PANEL_TOP - 20.0_f32).max(220.0_f32)
    } else {
        720.0_f32
    };
    let body_max_height = (max_panel_height - 40.0_f32 - 32.0_f32 - 20.0_f32).max(100.0_f32);

    let close_button = div()
        .size(28.0_f32)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(6.0_f32)
        .cursor(CursorIcon::Pointer)
        .hover(|style| style.bg(SURFACE_HOVER))
        .access(|access| access.role(Role::Button).label("閉じる"))
        .on_click(move |event| {
            event.stop_propagation();
            close_state.close_settings();
        })
        .child(icon(icons::CLOSE, 15.0_f32).text_color(TEXT_FAINT));

    let header = div()
        .w_full()
        .h(32.0_f32)
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            text("設定")
                .font_family(sans())
                .text_size(TYPE_H2)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(TEXT),
        )
        .child(close_button);

    let error_state = state.clone();
    let error = dyn_view(move || match error_state.settings.error.get() {
        Some(message) => text(message)
            .font_family(sans())
            .text_size(TYPE_CAPTION)
            .text_color(DANGER)
            .w_full()
            .mb(12.0_f32)
            .into_view(),
        None => div().into_view(),
    });

    let template_section = div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(10.0_f32)
        .mb(20.0_f32)
        .child(section_label("テンプレート"))
        .child(setting_row(
            TemplateField::Daily.item_label(),
            template_select(state, TemplateField::Daily),
        ))
        .child(setting_row(
            TemplateField::NewPage.item_label(),
            template_select(state, TemplateField::NewPage),
        ));

    let date_section = div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(10.0_f32)
        .mb(20.0_f32)
        .child(section_label("日時"))
        .child(setting_row(
            SettingsTextField::Timezone.label(),
            setting_text_input(state, SettingsTextField::Timezone),
        ))
        .child(setting_row(
            SettingsTextField::DayStart.label(),
            setting_text_input(state, SettingsTextField::DayStart),
        ));

    let divider = || {
        div()
            .w_full()
            .h(1.0_f32)
            .flex_none()
            .mb(20.0_f32)
            .bg(HAIRLINE)
    };

    let home_section = div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(10.0_f32)
        .child(section_label("ホーム"))
        .child(setting_row("既定の並び順", home_sort_control(state)));

    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .max_h(body_max_height)
        .overflow_y_scroll()
        .scrollbar_color(Color::TRANSPARENT)
        .child(error)
        .child(template_section)
        .child(divider())
        .child(date_section)
        .child(divider())
        .child(home_section);

    let panel = div()
        .w(PANEL_WIDTH)
        .bg(ELEVATED)
        .rounded(RADIUS_PANEL)
        .shadow(BoxShadow {
            offset_x: 0.0_f32,
            offset_y: 18.0_f32,
            blur: 44.0_f32,
            spread: 0.0_f32,
            color: Color::from_rgba(0x000000aa),
            inset: false,
        })
        .p(PANEL_PADDING)
        .flex()
        .flex_col()
        .gap(20.0_f32)
        .on_click(move |event| {
            event.stop_propagation();
            picker_click_state.settings.close_picker();
        })
        .child(header)
        .child(body);

    div()
        .absolute()
        .left(0.0_f32)
        .right(0.0_f32)
        .top(0.0_f32)
        .bottom(0.0_f32)
        .flex()
        .items_start()
        .justify_center()
        .pt(PANEL_TOP)
        .bg(SCRIM_SOFT)
        .node_ref(overlay_ref)
        .focusable()
        .on_click(move |event| {
            event.stop_propagation();
            click_state.close_settings();
        })
        .on_key_down(move |event| {
            if focused_editor_in_preedit() {
                return;
            }
            if focused_text_input() {
                if event.key == Key::Named(NamedKey::Tab) {
                    event.prevent_default();
                    event.stop_propagation();
                }
                return;
            }
            event.prevent_default();
            event.stop_propagation();
            let m = event.modifiers;
            let toggle = m.primary() && !m.alt && !m.shift && event.key.is_char(',');
            if !event.repeat && (event.key == Key::Named(NamedKey::Escape) || toggle) {
                if key_state.settings.picker.get_untracked().is_some() {
                    key_state.settings.close_picker();
                } else {
                    key_state.close_settings();
                }
            }
        })
        .child(panel)
        .child({
            let menu_state = state.clone();
            dyn_view(move || template_menu(&menu_state, window_width))
        })
        .into_view()
}
