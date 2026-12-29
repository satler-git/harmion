//! The shared card grid of the Folio shell: the home cards (design §6) and the
//! link / 2-hop cards under the body (design §8).
//!
//! The module is self-contained by design. It takes plain data plus an index
//! callback and never reads `FolioState`, so the home and links units can both
//! build it from whatever they hold.
//!
//! ## Images
//!
//! [`CardImage`] carries the attachment identity and, when the source has it,
//! the original bytes. A card with bytes draws the whole image contained in a
//! tall band on the card's raised surface, so covers and screenshots stay
//! recognizable; a known image whose bytes are not available keeps the quiet
//! placeholder band (`home.elyx` `card4`).
//!
//! ## The excerpt fade
//!
//! AntiWebUI backgrounds are a single [`Color`], and its SVG gradients
//! interpolate a fully transparent stop as black, which draws a dark band over
//! the surface. The fade is therefore a small absolutely positioned RGBA image:
//! transparent for the first four lines and the card surface at the bottom, so
//! only the fifth line is dissolved. Its colour follows the card's hover surface
//! through the card's [`Interaction`].

use super::*;
use crate::editor_proof::{LinkGesture, link_gesture};
use crate::folio_theme::{
    ACCENT, ACCENT_QUIET, BG, CONTROL_BORDER, HAIRLINE, LINE_EXCERPT, LINE_TITLE, MISSING,
    RADIUS_PANEL, RADIUS_ROUND, SURFACE, SURFACE_HOVER, SURFACE_RAISED, TEXT, TEXT_FAINT,
    TEXT_MUTED, TYPE_CARD_EXCERPT, TYPE_CARD_TITLE,
};
use harmion_wiki_core::{CardExcerptLine, CardMarker, structured_card_excerpt_with};

/// Card width from design §6 (`220×220`, 16px gaps, 20px sides).
pub(crate) const CARD_WIDTH: f32 = 220.0;
/// Card height from design §6.
pub(crate) const CARD_HEIGHT: f32 = 220.0;
/// Gap between cards of one row.
pub(crate) const COLUMN_GAP: f32 = 16.0;
/// Gap between rows of the same group: equal to [`COLUMN_GAP`].
pub(crate) const ROW_GAP: f32 = 16.0;
/// Gap between groups of different origin (top links vs 2-hop, and one via's
/// 2-hop group vs the next).
pub(crate) const GROUP_GAP: f32 = 32.0;
/// Padding on the left and right of the grid.
pub(crate) const H_PADDING: f32 = 20.0;
/// The design is a six-column grid at full width; narrow windows drop columns.
pub(crate) const MAX_COLUMNS: usize = 6;

const CARD_PADDING: f32 = 18.0;
const CARD_RADIUS: f32 = RADIUS_PANEL;
const TITLE_SIZE: f32 = TYPE_CARD_TITLE;
const TITLE_LINE: f32 = TITLE_SIZE * LINE_TITLE;
const EXCERPT_SIZE: f32 = TYPE_CARD_EXCERPT;
const CARD_GAP: f32 = 6.0;
const ANCHOR_PADDING_X: f32 = 15.0;
const ANCHOR_PADDING_Y: f32 = 14.0;
/// The fade at the bottom of the excerpt area: transparent at the top and the
/// card surface at the bottom. The ramp holds transparent for its first 35%.
const FADE_HEIGHT: f32 = 26.0;
const FADE_HOLD: f32 = 0.35;
const FADE_WIDTH: f32 = CARD_WIDTH - 2.0 * CARD_PADDING;
const IMAGE_HEIGHT: f32 = 128.0;
/// The image band gives space back to the excerpt until the excerpt fits, but
/// never shrinks below this.
const IMAGE_MIN_HEIGHT: f32 = 96.0;
const IMAGE_ICON: f32 = 24.0;
const TASK_BOX_SIZE: f32 = 12.0;
const TASK_GAP: f32 = 6.0;
const TASK_CHECK_SIZE: f32 = 9.0;

type CardClick = Rc<dyn Fn(LinkGesture)>;
type IndexOpener = Rc<dyn Fn(usize, LinkGesture)>;
type PageOpener = Rc<dyn Fn(&str, LinkGesture)>;

/// The image of a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CardImage {
    /// Identifies the image for the loader. `None` when the page is known
    /// to have an image but its attachment id is not resolved yet.
    pub(crate) id: Option<String>,
    /// The attachment original when it has been fetched and verified.
    pub(crate) bytes: Option<Arc<[u8]>>,
}

/// One card's data. `anchor` selects the 2-hop variant from design §8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Card {
    pub(crate) title: String,
    pub(crate) excerpt: String,
    pub(crate) image: Option<CardImage>,
    pub(crate) anchor: bool,
    /// A link target that does not exist yet, shown as a quiet card.
    pub(crate) missing: bool,
}

/// A page as the link region sees it: identity plus what a card shows.
///
/// Kept separate from [`Card`] so the dedup below can key on the id while the
/// renderer never has to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PageCard {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) excerpt: String,
    pub(crate) image: Option<CardImage>,
    pub(crate) missing: bool,
}

impl PageCard {
    /// The normal card for this page.
    pub(crate) fn card(&self) -> Card {
        Card {
            title: self.title.clone(),
            excerpt: self.excerpt.clone(),
            image: self.image.clone(),
            anchor: false,
            missing: self.missing,
        }
    }

    /// The 2-hop anchor card for this page. Anchors show a title only.
    pub(crate) fn anchor_card(&self) -> Card {
        Card {
            title: self.title.clone(),
            excerpt: String::new(),
            image: None,
            anchor: true,
            missing: self.missing,
        }
    }
}

/// One 2-hop row: the page it was reached through, then its children.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TwoHopRow {
    pub(crate) anchor: PageCard,
    pub(crate) children: Vec<PageCard>,
}

/// What the links region shows after deduplication: the flat top row and the
/// 2-hop rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkRows {
    pub(crate) top: Vec<PageCard>,
    pub(crate) rows: Vec<TwoHopRow>,
}

/// Applies the deduplication rules of design §8:
///
/// - direct links and backlinks merge into one flat top row, so a mutual link
///   appears once;
/// - a page used as a 2-hop anchor stays in the top row when it is a direct
///   link or backlink; the anchor is repeated as the 2-hop heading;
/// - a page shown in the top row is not shown as a child;
/// - no page is shown as a child while it is an anchor of any row, so the
///   same page never appears twice across rows;
/// - a row whose children were all deduplicated away is dropped, and its
///   anchor stays in the top row when it was a direct link or backlink (it is
///   not shown as a via, so the top row is where it belongs).
///
/// The order of the inputs is kept. Duplicate children inside one row are
/// dropped too.
pub(crate) fn dedupe_links(
    direct: &[PageCard],
    backlinks: &[PageCard],
    two_hop: &[TwoHopRow],
) -> LinkRows {
    let mut seen = BTreeSet::new();
    let mut top = Vec::new();
    for page in direct.iter().chain(backlinks) {
        if seen.insert(page.id.clone()) {
            top.push(page.clone());
        }
    }

    let anchor_ids: BTreeSet<&str> = two_hop.iter().map(|row| row.anchor.id.as_str()).collect();
    let top_ids: BTreeSet<&str> = top.iter().map(|page| page.id.as_str()).collect();
    let rows: Vec<TwoHopRow> = two_hop
        .iter()
        .filter_map(|row| {
            let mut child_seen = BTreeSet::new();
            let children: Vec<PageCard> = row
                .children
                .iter()
                .filter(|child| {
                    !top_ids.contains(child.id.as_str())
                        && !anchor_ids.contains(child.id.as_str())
                        && child_seen.insert(child.id.clone())
                })
                .cloned()
                .collect();
            (!children.is_empty()).then(|| TwoHopRow {
                anchor: row.anchor.clone(),
                children,
            })
        })
        .collect();

    LinkRows { top, rows }
}

/// How many `CARD_WIDTH` cards fit in `width`, capped at [`MAX_COLUMNS`].
///
/// `width` is the grid's own width, padding included. An unknown (zero or
/// non-finite) width falls back to one column until the first resize.
pub(crate) fn column_count(width: f32) -> usize {
    if !width.is_finite() || width <= 0.0 {
        return 1;
    }
    let usable = width - 2.0 * H_PADDING;
    let fit = ((usable + COLUMN_GAP) / (CARD_WIDTH + COLUMN_GAP)).floor();
    (fit as i64).clamp(1, MAX_COLUMNS as i64) as usize
}

/// The rendered width of a grid with `columns` cards: the cards plus the gaps
/// between them. Centering this width leaves equal margins, never less than
/// [`H_PADDING`] on each side.
pub(crate) fn grid_width(columns: usize) -> f32 {
    let columns = columns.clamp(1, MAX_COLUMNS) as f32;
    columns * CARD_WIDTH + (columns - 1.0) * COLUMN_GAP
}

/// A full-width card grid. `on_open` is called with the card's index when it is
/// clicked. The column count follows the grid's own width.
#[cfg(test)]
pub(crate) fn card_grid(cards: Vec<Card>, on_open: impl Fn(usize) + 'static) -> View {
    card_grid_with_gesture(move || cards.clone(), move |index, _| on_open(index))
}

/// A full-width card grid whose cards are rebuilt reactively from `cards`.
/// `on_open` receives the clicked card's index and the browser-style gesture
/// from its modifiers (D-52).
pub(crate) fn card_grid_with_gesture(
    cards: impl Fn() -> Vec<Card> + 'static,
    on_open: impl Fn(usize, LinkGesture) + 'static,
) -> View {
    let width = signal(0.0_f32);
    let on_open: IndexOpener = Rc::new(on_open);
    div()
        .w_full()
        .on_resized(move |w, _| width.set_if_changed(w))
        .child(dyn_view(move || {
            let cards = cards();
            let columns = column_count(width.get());
            let mut grid = div()
                .w(grid_width(columns))
                .flex()
                .flex_col()
                .row_gap(ROW_GAP);
            for (row_index, row) in cards.chunks(columns).enumerate() {
                let mut line = div().w_full().flex().flex_row().column_gap(COLUMN_GAP);
                for (offset, card) in row.iter().enumerate() {
                    let index = row_index * columns + offset;
                    let on_open = on_open.clone();
                    let on_click: CardClick = Rc::new(move |gesture| on_open(index, gesture));
                    line = line.child(card_view(card, &on_click));
                }
                grid = grid.child(line);
            }
            div().w_full().flex().justify_center().child(grid)
        }))
        .into_view()
}

/// The body's link and 2-hop region (design §8): a cushion with a 1px rule
/// followed by the flat top grid and one group per 2-hop via. Cards inside one
/// group use equal row and column gaps; groups of different origin are
/// separated by the wider [`GROUP_GAP`]. It renders nothing (not even the
/// cushion) when there are no links.
pub(crate) fn link_region(
    rows: impl Fn() -> LinkRows + 'static,
    on_open: impl Fn(&str, LinkGesture) + 'static,
) -> View {
    let width = signal(0.0_f32);
    let on_open: PageOpener = Rc::new(on_open);
    div()
        .w_full()
        .on_resized(move |w, _| width.set_if_changed(w))
        .child(dyn_view(move || {
            let rows = rows();
            if rows.top.is_empty() && rows.rows.is_empty() {
                return div().into_view();
            }
            let columns = column_count(width.get());
            let grid_width = grid_width(columns);
            let mut groups: Vec<Div> = Vec::new();
            if !rows.top.is_empty() {
                let mut group = div().w(grid_width).flex().flex_col().row_gap(ROW_GAP);
                for chunk in rows.top.chunks(columns) {
                    let mut line = div().w(grid_width).flex().flex_row().column_gap(COLUMN_GAP);
                    for page in chunk {
                        let on_click = page_click(&on_open, &page.id);
                        line = line.child(card_view(&page.card(), &on_click));
                    }
                    group = group.child(line);
                }
                groups.push(group);
            }
            for row in &rows.rows {
                // The anchor and its children share one wrapping grid, in
                // order, so wrapped lines start at the left edge instead of
                // leaving the anchor's column empty.
                let mut group = div().w(grid_width).flex().flex_col().row_gap(ROW_GAP);
                let mut cards = vec![(row.anchor.anchor_card(), row.anchor.id.clone())];
                cards.extend(
                    row.children
                        .iter()
                        .map(|child| (child.card(), child.id.clone())),
                );
                for chunk in cards.chunks(columns) {
                    let mut line = div().w(grid_width).flex().flex_row().column_gap(COLUMN_GAP);
                    for (card, page_id) in chunk {
                        let on_click = page_click(&on_open, page_id);
                        line = line.child(card_view(card, &on_click));
                    }
                    group = group.child(line);
                }
                groups.push(group);
            }
            let mut region = div().w_full().flex().flex_col().items_center();
            for (index, group) in groups.into_iter().enumerate() {
                if index > 0 {
                    region = region.child(div().w_full().h(GROUP_GAP).flex_none());
                }
                region = region.child(group);
            }
            div()
                .w_full()
                .flex()
                .flex_col()
                .child(cushion())
                .child(region)
                .into_view()
        }))
        .into_view()
}

/// The blank space between the body's last line and the links: 107px above the
/// rule and 40px below it (mockup `links.elyx` cushion).
fn cushion() -> Div {
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .pt(107.0_f32)
        .pb(40.0_f32)
        .px(H_PADDING)
        .child(div().w_full().h(1.0_f32).bg(HAIRLINE))
}

fn page_click(on_open: &PageOpener, id: &str) -> CardClick {
    let on_open = on_open.clone();
    let id = id.to_owned();
    Rc::new(move |gesture| on_open(&id, gesture))
}

fn card_view(card: &Card, on_click: &CardClick) -> Div {
    if card.anchor {
        return anchor_card(card, on_click);
    }

    let interaction = Interaction::new();
    let mut root = card_root(card, on_click)
        .interaction(interaction)
        .p(CARD_PADDING)
        .gap(CARD_GAP);
    root = root.child(card_title(card));
    if card.missing {
        return root;
    }
    match &card.image {
        // Title → full-bleed image band → excerpt. The excerpt keeps the same
        // four-side padding as a text card; when it needs more lines than the
        // remaining space the image band gives height back (down to
        // `IMAGE_MIN_HEIGHT`) so the fade only covers text that is clipped.
        Some(_) => {
            let image_height = signal(IMAGE_HEIGHT);
            let sizing = image_height;
            let excerpt = excerpt_area(&card.excerpt, interaction, move |text_h, box_h| {
                let current = sizing.get_untracked();
                if current <= IMAGE_MIN_HEIGHT {
                    return;
                }
                let deficit = text_h - box_h;
                if deficit > 0.5 {
                    sizing.set_if_changed((current - deficit).max(IMAGE_MIN_HEIGHT));
                }
            });
            let band = div()
                .w(CARD_WIDTH)
                .ml(-CARD_PADDING)
                .mr(-CARD_PADDING)
                .flex_none()
                .dyn_style(move |mut style| {
                    style.height = Some(Length::Px(image_height.get()));
                    style
                })
                .child(image_slot(card.image.as_ref().expect("an image card")));
            root = root.child(band);
            if !card.excerpt.is_empty() {
                root = root.child(excerpt);
            }
        }
        // Title then excerpt; the excerpt fills the rest of the padded content
        // area and fades at its bottom edge.
        None => {
            if !card.excerpt.is_empty() {
                root = root.child(excerpt_area(&card.excerpt, interaction, |_, _| {}));
            }
        }
    }
    root
}

/// The structured excerpt is encoded into a string so `Card` keeps its plain
/// `excerpt` field for callers while the line structure (depth, marker and
/// resolved text) survives to the renderer. A leading record separator that
/// cannot begin normal prose marks the encoded form; plain strings still work
/// and are parsed with the same structured excerpt parser.
const EXCERPT_MAGIC: &str = "\u{1e}fx1\u{1f}";

/// Resolve a Summary's raw excerpt through the core structured excerpt parser
/// and encode the resulting lines for [`Card`].
pub(crate) fn encode_card_excerpt(raw: &str, resolve: &dyn Fn(&str) -> Option<String>) -> String {
    let lines = structured_card_excerpt_with(raw, 6, 160, resolve);
    if lines.is_empty() {
        return String::new();
    }
    let mut out = String::from(EXCERPT_MAGIC);
    for line in lines {
        out.push_str(&line.depth.to_string());
        out.push('\u{1f}');
        let marker = match line.marker {
            CardMarker::None => "0".to_owned(),
            CardMarker::Heading(level) => format!("1:{level}"),
            CardMarker::Bullet(_) => "2".to_owned(),
            CardMarker::Ordered { .. } => "3".to_owned(),
            CardMarker::Quote => "4".to_owned(),
            CardMarker::Task { checked } => format!("5:{}", usize::from(checked)),
        };
        out.push_str(&marker);
        out.push('\u{1f}');
        out.push_str(&line.text);
        out.push('\u{1e}');
    }
    out
}

fn decode_card_excerpt(raw: &str) -> Vec<CardExcerptLine> {
    let Some(body) = raw.strip_prefix(EXCERPT_MAGIC) else {
        return structured_card_excerpt_with(raw, 6, usize::MAX, &|_| None);
    };
    let mut lines = Vec::new();
    for record in body.split('\u{1e}') {
        if record.is_empty() {
            continue;
        }
        let mut parts = record.splitn(3, '\u{1f}');
        let Some(depth) = parts.next().and_then(|value| value.parse::<usize>().ok()) else {
            continue;
        };
        let Some(marker_code) = parts.next() else {
            continue;
        };
        let Some(text) = parts.next() else {
            continue;
        };
        let marker = if marker_code == "2" {
            CardMarker::Bullet('-')
        } else if marker_code == "3" {
            CardMarker::Ordered {
                number: 1,
                delimiter: '.',
            }
        } else if marker_code == "4" {
            CardMarker::Quote
        } else if let Some(checked) = marker_code
            .strip_prefix("5:")
            .and_then(|value| value.parse::<u8>().ok())
        {
            CardMarker::Task {
                checked: checked != 0,
            }
        } else if let Some(level) = marker_code
            .strip_prefix("1:")
            .and_then(|value| value.parse::<u8>().ok())
        {
            CardMarker::Heading(level)
        } else {
            CardMarker::None
        };
        lines.push(CardExcerptLine {
            depth,
            marker,
            text: text.to_owned(),
        });
    }
    lines.truncate(6);
    lines
}

/// The excerpt region: it fills the remaining content height, clips, and shows
/// the fade at its own bottom edge only while the text actually overflows.
fn excerpt_area(
    excerpt: &str,
    interaction: Interaction,
    on_measure: impl Fn(f32, f32) + 'static,
) -> Div {
    if excerpt.is_empty() {
        return div().flex_1().min_h(0.0_f32);
    }
    let lines = decode_card_excerpt(excerpt);
    if lines.is_empty() {
        return div().flex_1().min_h(0.0_f32);
    }
    let text_height = signal(0.0_f32);
    let box_height = signal(0.0_f32);
    let overflow = signal(false);
    let on_measure = Rc::new(on_measure);
    let refresh = {
        Rc::new(move |text: Option<f32>, box_h: Option<f32>| {
            if let Some(h) = text {
                text_height.set_if_changed(h);
            }
            if let Some(h) = box_h {
                box_height.set_if_changed(h);
            }
            let t = text_height.get_untracked();
            let b = box_height.get_untracked();
            overflow.set_if_changed(b > 0.0 && t > b + 0.5);
            on_measure(t, b);
        })
    };
    let text_refresh = refresh.clone();
    let box_refresh = refresh;
    div()
        .w_full()
        .flex_1()
        .min_h(0.0_f32)
        .overflow_clip()
        .relative()
        .on_resized(move |_, h| box_refresh(None, Some(h)))
        .child(
            div()
                .w_full()
                .on_resized(move |_, h| text_refresh(Some(h), None))
                .child(excerpt_lines_view(&lines)),
        )
        .child(dyn_view(move || {
            if overflow.get() {
                fade(interaction.hovered()).into_view()
            } else {
                div().into_view()
            }
        }))
}

fn excerpt_lines_view(lines: &[CardExcerptLine]) -> Div {
    let (sans, _) = super::fonts();
    let text_center = excerpt_text_center(sans.as_str());
    let mut list = div().w_full().flex().flex_col();
    for line in lines {
        let bullet = matches!(line.marker, CardMarker::Bullet(_));
        let task = matches!(line.marker, CardMarker::Task { .. });
        let indent = if bullet || task {
            line.depth.min(3) as f32 * 9.0
        } else {
            0.0
        };
        let mut row = div()
            .w_full()
            .min_w(0.0_f32)
            .pl(indent)
            .flex()
            .flex_row()
            .items_start();
        if bullet {
            row = row
                .child(
                    text("•")
                        .font_family(sans.as_str())
                        .text_size(EXCERPT_SIZE)
                        .line_height(LineHeight::Relative(LINE_EXCERPT))
                        .text_color(TEXT_FAINT)
                        .w(8.0_f32)
                        .flex_none(),
                )
                .child(div().w(4.0_f32).flex_none());
        } else if let CardMarker::Task { checked } = line.marker {
            let mut box_view = div()
                .size(TASK_BOX_SIZE)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(RADIUS_ROUND);
            if checked {
                box_view = box_view.bg(ACCENT).child(
                    icon(icons::CHECK, TASK_CHECK_SIZE)
                        .text_color(BG)
                        .text_stroke(0.25_f32, BG),
                );
            } else {
                box_view = box_view
                    .bg(Color::TRANSPARENT)
                    .border(1.0_f32)
                    .border_color(CONTROL_BORDER);
            }
            let box_top = (text_center - TASK_BOX_SIZE * 0.5).max(0.0);
            row = row
                .child(
                    div()
                        .w(TASK_BOX_SIZE)
                        .h(EXCERPT_SIZE * LINE_EXCERPT)
                        .flex_none()
                        .flex()
                        .items_start()
                        .justify_center()
                        .child(box_view.mt(box_top)),
                )
                .child(div().w(TASK_GAP).flex_none());
        }
        let checked = matches!(line.marker, CardMarker::Task { checked: true });
        row = row.child(
            text(line.text.clone())
                .font_family(sans.as_str())
                .text_size(EXCERPT_SIZE)
                .line_height(LineHeight::Relative(LINE_EXCERPT))
                .text_color(if checked { TEXT_FAINT } else { TEXT_MUTED })
                .flex_1()
                .min_w(0.0_f32),
        );
        list = list.child(row);
    }
    list
}

/// The vertical centre of the excerpt font's glyphs on one line, measured
/// from the top of its line box. A task checkbox puts its centre here so it
/// sits on the first text line instead of on the full line box's centre.
fn excerpt_text_center(font: &str) -> f32 {
    let line_height = EXCERPT_SIZE * LINE_EXCERPT;
    let style = Style::default()
        .font_family(font)
        .text_size(EXCERPT_SIZE)
        .line_height(LineHeight::Relative(LINE_EXCERPT));
    let mut computed = ComputedStyle::default();
    style.apply_to(&mut computed);
    let shape = anti_webui::core::text::ShapeStyle::from_computed(&computed, Scale::ONE);
    anti_webui::core::text::with_text(|ts| {
        let mut layout = anti_webui::core::text::TextLayout::default();
        layout.shape(ts, "あAg", 1, &shape);
        layout.break_lines(None);
        let Some(line) = layout.layout.lines().next() else {
            return line_height * 0.5;
        };
        let metrics = line.metrics();
        (metrics.content_block_min_coord + metrics.content_block_max_coord) * 0.5
    })
}

/// The shared card chrome: fixed size, rounded, `SURFACE` that lifts to
/// `SURFACE_HOVER`, clickable, and announced as a button named by its title.
fn card_root(card: &Card, on_click: &CardClick) -> Div {
    div()
        .w(CARD_WIDTH)
        .h(CARD_HEIGHT)
        .flex_none()
        .flex()
        .flex_col()
        .rounded(CARD_RADIUS)
        .overflow_clip()
        .bg(SURFACE)
        .hover(|style| style.bg(SURFACE_HOVER))
        .cursor(CursorIcon::Pointer)
        .access({
            let title = card.title.clone();
            move |access| access.role(Role::Button).label(title.clone())
        })
        .on_click({
            let on_click = on_click.clone();
            move |event| on_click(link_gesture(event.modifiers))
        })
        .on_pointer_down(|event| {
            if matches!(event.button, Some(PointerButton::Middle)) {
                // Keep the press from moving focus (or starting any selection
                // gesture); the background tab opens on auxclick.
                event.prevent_default();
            }
        })
        .on_aux_click({
            let on_click = on_click.clone();
            move |event| {
                if matches!(event.button, Some(PointerButton::Middle)) {
                    event.stop_propagation();
                    on_click(LinkGesture::Background);
                }
            }
        })
}

/// The 2-hop anchor from design §8: no excerpt, no image, the title centered
/// on the card surface. A 2-hop heading is a page in its own right, not a
/// decorated path marker.
fn anchor_card(card: &Card, on_click: &CardClick) -> Div {
    div()
        .w(CARD_WIDTH)
        .h(CARD_HEIGHT)
        .flex_none()
        .flex()
        .flex_row()
        .rounded(CARD_RADIUS)
        .overflow_clip()
        .bg(ACCENT_QUIET)
        .hover(|style| style.bg(SURFACE_HOVER))
        .cursor(CursorIcon::Pointer)
        .access({
            let title = card.title.clone();
            move |access| access.role(Role::Button).label(title.clone())
        })
        .on_click({
            let on_click = on_click.clone();
            move |event| on_click(link_gesture(event.modifiers))
        })
        .on_pointer_down(|event| {
            if matches!(event.button, Some(PointerButton::Middle)) {
                event.prevent_default();
            }
        })
        .on_aux_click({
            let on_click = on_click.clone();
            move |event| {
                if matches!(event.button, Some(PointerButton::Middle)) {
                    event.stop_propagation();
                    on_click(LinkGesture::Background);
                }
            }
        })
        .child(
            div()
                .flex_1()
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px(ANCHOR_PADDING_X)
                .py(ANCHOR_PADDING_Y)
                .child(
                    card_title(card)
                        .text_align(TextAlign::Center)
                        .max_h(TITLE_LINE * 2.0)
                        .overflow_clip(),
                ),
        )
}

/// A title at the top of the card: SemiBold `TEXT`, at most two lines.
///
/// There is no line clamp in AntiWebUI, so the two-line limit is the title's own
/// height; a longer title is clipped at the second line instead of pushing the
/// excerpt out of the fixed card.
fn card_title(card: &Card) -> Text {
    let color = if card.missing { MISSING } else { TEXT };
    ui_text(fit_title(&card.title), TITLE_SIZE, color)
        .w_full()
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(LineHeight::Relative(LINE_TITLE))
        .max_h(TITLE_LINE * 2.0)
        .overflow_clip()
}

/// Fits a title to the card's two-line box with an ellipsis. The body font is
/// proportional, so this measures wide (CJK) glyphs at a full em and narrow
/// ones at a conservative fraction of it: a title never grows past two lines
/// and pushes the image band or excerpt.
/// Conservative wide-glyph test for fitting UI text (CJK, kana, hangul,
/// full-width forms and emoji take a full em).
fn is_wide_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115f
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe6f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1faff
            | 0x20000..=0x3fffd
    )
}

fn fit_title(title: &str) -> String {
    const MAX_WIDTH: f32 = CARD_WIDTH - 2.0 * CARD_PADDING;
    // Conservative advances: wide glyphs take a full em (with a little room),
    // narrow ones most of their em, and the greedy wrap keeps the ellipsis on
    // the second line.
    let width_of = |ch: char| {
        if is_wide_char(ch) {
            TITLE_SIZE * 1.08
        } else {
            TITLE_SIZE * 0.72
        }
    };
    let ellipsis_width = width_of('…');
    let mut out: Vec<char> = Vec::new();
    let mut lines = 1usize;
    let mut line_width = 0.0f32;
    for ch in title.chars() {
        let width = width_of(ch);
        if line_width + width > MAX_WIDTH {
            if lines == 2 {
                while !out.is_empty() && line_width + ellipsis_width > MAX_WIDTH {
                    if let Some(removed) = out.pop() {
                        line_width -= width_of(removed);
                    }
                }
                out.push('…');
                return out.into_iter().collect();
            }
            lines += 1;
            line_width = 0.0;
        }
        line_width += width;
        out.push(ch);
    }
    out.into_iter().collect()
}
/// The image band for a card: the original when it is available, otherwise the
/// quiet placeholder. See the module docs.
fn image_slot(image: &CardImage) -> Div {
    let band = div()
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(SURFACE_RAISED)
        .overflow_clip();
    if let Some(bytes) = &image.bytes {
        return band.child(
            img(ImageSource::Bytes(bytes.clone()))
                .w_full()
                .h_full()
                .object_fit(ObjectFit::Contain),
        );
    }
    band.child(icon(icons::PHOTO, IMAGE_ICON).text_color(TEXT_FAINT))
}

/// A transparent-to-surface ramp over the fifth line of the excerpt.
///
/// AntiWebUI's SVG gradients interpolate the fully transparent stop as black, so
/// the fade is an in-memory RGBA image instead: every row is the card surface
/// with an alpha that holds at zero for the first four lines and reaches one at
/// the bottom. The image is built once and shared by every card.
fn fade(hovered: bool) -> Div {
    div()
        .absolute()
        .left(0.0_f32)
        .bottom(0.0_f32)
        .w(FADE_WIDTH)
        .h(FADE_HEIGHT)
        .pointer_events_none()
        .bg_image(fade_image(hovered))
        .bg_size(BackgroundSize::Size(
            Length::Percent(100.0),
            Length::Percent(100.0),
        ))
        .bg_repeat(BackgroundRepeat::NoRepeat)
}

fn fade_image(hovered: bool) -> ImageSource {
    static REST: OnceLock<ImageSource> = OnceLock::new();
    static HOVER: OnceLock<ImageSource> = OnceLock::new();
    let surface = if hovered { SURFACE_HOVER } else { SURFACE };
    if hovered {
        HOVER.get_or_init(|| fade_ramp(surface)).clone()
    } else {
        REST.get_or_init(|| fade_ramp(surface)).clone()
    }
}

/// One row per pixel of the fade: the surface with a held then rising alpha.
fn fade_ramp(surface: Color) -> ImageSource {
    let rows = FADE_HEIGHT as u32;
    let mut pixels = Vec::with_capacity((rows * 4) as usize);
    for y in 0..rows {
        let t = y as f32 / (rows - 1) as f32;
        let alpha = ((t - FADE_HOLD) / (1.0 - FADE_HOLD)).clamp(0.0, 1.0);
        pixels.extend_from_slice(&[
            (surface.r * 255.0).round() as u8,
            (surface.g * 255.0).round() as u8,
            (surface.b * 255.0).round() as u8,
            (alpha * 255.0).round() as u8,
        ]);
    }
    ImageSource::rgba(1, rows, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anti_webui::core::Ui;
    use anti_webui::core::event::{Modifiers, PointerButton, WindowEvent};
    use anti_webui::core::geometry::{PointF, Scale, SizeI};
    use anti_webui::core::tree::{NodeId, NodeKind, with_doc};

    fn page(id: &str, title: &str) -> PageCard {
        PageCard {
            id: id.to_owned(),
            title: title.to_owned(),
            excerpt: format!("{title} の抜粋"),
            image: None,
            missing: false,
        }
    }

    fn card(title: &str, excerpt: &str) -> Card {
        Card {
            title: title.to_owned(),
            excerpt: excerpt.to_owned(),
            image: None,
            anchor: false,
            missing: false,
        }
    }

    fn mount(cards: Vec<Card>) -> Ui {
        let mut ui = Ui::new(move || card_grid(cards.clone(), |_| {}));
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1440, 900),
            scale: Scale::ONE,
        });
        ui.update();
        ui.update();
        ui
    }

    fn mount_region(rows: LinkRows, on_open: impl Fn(&str, LinkGesture) + 'static) -> Ui {
        let on_open = Rc::new(on_open);
        let mut ui = Ui::new(move || {
            let rows = rows.clone();
            let on_open = on_open.clone();
            link_region(
                move || rows.clone(),
                move |id, gesture| on_open(id, gesture),
            )
        });
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1440, 900),
            scale: Scale::ONE,
        });
        ui.update();
        ui.update();
        ui
    }

    /// Every text node under the root, in tree order.
    fn texts() -> Vec<String> {
        with_doc(|d| {
            let mut out = Vec::new();
            let Some(root) = d.root else {
                return out;
            };
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                let node = &d.nodes[id];
                if let NodeKind::Text(text) = &node.kind {
                    out.push(text.text.trim_end().to_owned());
                }
                stack.extend(node.children.iter().rev().copied());
            }
            out
        })
    }

    fn find_text(wanted: &str) -> NodeId {
        with_doc(|d| {
            let root = d.root.expect("root");
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                let node = &d.nodes[id];
                if let NodeKind::Text(text) = &node.kind
                    && text.text.trim_end() == wanted
                {
                    return id;
                }
                stack.extend(node.children.iter().copied());
            }
            panic!("no text node {wanted:?}");
        })
    }

    /// The fixed-size card that holds `title`.
    fn card_root(title: &str) -> NodeId {
        let mut id = find_text(title);
        with_doc(|d| {
            loop {
                let node = &d.nodes[id];
                if node.rect.width == CARD_WIDTH as i32 && node.rect.height == CARD_HEIGHT as i32 {
                    return id;
                }
                id = node.parent.expect("a card around the title");
            }
        })
    }

    fn children(id: NodeId) -> Vec<NodeId> {
        with_doc(|d| d.nodes[id].children.clone())
    }

    fn height(id: NodeId) -> i32 {
        with_doc(|d| d.nodes[id].rect.height)
    }

    fn top(id: NodeId) -> i32 {
        with_doc(|d| d.nodes[id].abs.y)
    }

    fn left(id: NodeId) -> i32 {
        with_doc(|d| d.nodes[id].abs.x)
    }

    fn click_with(ui: &mut Ui, id: NodeId, modifiers: Modifiers) {
        click_button(ui, id, PointerButton::Primary, modifiers);
    }

    fn click_button(ui: &mut Ui, id: NodeId, button: PointerButton, modifiers: Modifiers) {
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
                button,
                pressed,
                modifiers,
                time: if pressed { 0 } else { 5 },
            });
        }
        ui.update();
    }

    #[test]
    fn a_grid_renders_every_card_and_title() {
        let _ui = mount(vec![
            card("Alpha", "one"),
            card("Beta", "two"),
            card("Gamma", "three"),
        ]);
        let texts = texts();
        let titles: Vec<&String> = texts
            .iter()
            .filter(|text| matches!(text.as_str(), "Alpha" | "Beta" | "Gamma"))
            .collect();
        assert_eq!(titles, vec!["Alpha", "Beta", "Gamma"]);
        assert_eq!(
            texts.iter().filter(|text| **text == "one").count(),
            1,
            "{texts:?}"
        );
    }

    #[test]
    fn an_empty_grid_renders_nothing() {
        let _ui = mount(Vec::new());
        assert!(texts().is_empty(), "{:?}", texts());
    }

    #[test]
    fn an_image_card_puts_the_slot_between_title_and_excerpt() {
        let _ui = mount(vec![Card {
            title: "写真".to_owned(),
            excerpt: "短い抜粋".to_owned(),
            image: Some(CardImage {
                id: Some("a-1".to_owned()),
                bytes: None,
            }),
            anchor: false,
            missing: false,
        }]);
        let root = card_root("写真");
        let kids = children(root);
        assert_eq!(kids.len(), 3, "title, image slot, excerpt");
        let slot = kids[1];
        assert_eq!(height(slot), IMAGE_HEIGHT as i32);
        assert!(top(slot) > top(find_text("写真")));
        assert!(top(slot) < top(find_text("短い抜粋")));
    }

    fn backend_fade_nodes(root: NodeId) -> Vec<anti_webui::core::geometry::RectI> {
        with_doc(|d| {
            let mut out = Vec::new();
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                let node = &d.nodes[id];
                if node.computed.background_image.is_some()
                    && let Some(rect) = d.window_rect(id)
                {
                    out.push(rect);
                }
                stack.extend(node.children.iter().copied());
            }
            out
        })
    }

    #[test]
    fn the_fade_sits_at_the_bottom_of_the_content_only_when_the_excerpt_overflows() {
        let _short = mount(vec![card("短い", "短い抜粋")]);
        let short_root = card_root("短い");
        assert!(backend_fade_nodes(short_root).is_empty());

        let long_text =
            "長い抜粋の文章を何度も繰り返してカードの高さを超えるようにする。".repeat(8);
        let _long = mount(vec![card("長い", &long_text)]);
        let long_root = card_root("長い");
        let fades = backend_fade_nodes(long_root);
        assert_eq!(fades.len(), 1, "one fade for a clipped excerpt");
        let root_rect = with_doc(|d| d.window_rect(long_root).expect("card rect"));
        assert_eq!(
            fades[0].bottom(),
            root_rect.bottom() - CARD_PADDING as i32,
            "the fade ends at the content area's bottom edge, above the card padding"
        );
    }

    #[test]
    fn an_empty_excerpt_card_renders_only_the_title() {
        let _ui = mount(vec![card("空ページ", "")]);
        let root = card_root("空ページ");
        assert_eq!(children(root), vec![find_text("空ページ")]);
    }

    #[test]
    fn a_long_title_is_clamped_above_the_excerpt_without_overlap() {
        let long = "とても長いタイトルのカードでサムネイルと抜粋を押し下げないラベル".repeat(4);
        let _ui = mount(vec![card(&long, "抜粋テキスト")]);
        let shown = fit_title(&long);
        assert!(
            shown.ends_with('…'),
            "the long title is ellipsized: {shown:?}"
        );
        let title = find_text(&shown);
        let excerpt = find_text("抜粋テキスト");
        let card = card_root(&shown);
        let (title_rect, excerpt_rect, card_rect) = with_doc(|d| {
            (
                d.window_rect(title).expect("title laid out"),
                d.window_rect(excerpt).expect("excerpt laid out"),
                d.window_rect(card).expect("card laid out"),
            )
        });
        assert!(
            title_rect.height <= (TITLE_LINE * 2.0).ceil() as i32 + 2,
            "the title takes at most two lines: {title_rect:?}"
        );
        assert!(
            title_rect.bottom() <= excerpt_rect.y,
            "the excerpt starts below the title: {title_rect:?} vs {excerpt_rect:?}"
        );
        assert!(
            title_rect.bottom() <= card_rect.bottom(),
            "the title stays inside the card"
        );
    }

    #[test]
    fn an_anchor_card_has_no_excerpt_and_no_colored_guide() {
        let _ui = mount(vec![Card {
            title: "固定費の見直し".to_owned(),
            excerpt: "これは出てはいけない".to_owned(),
            image: Some(CardImage {
                id: None,
                bytes: None,
            }),
            anchor: true,
            missing: false,
        }]);
        let title = find_text("固定費の見直し");
        let root = with_doc(|d| {
            let inner = d.nodes[title].parent.expect("the centered title box");
            d.nodes[inner].parent.expect("the anchor card")
        });
        let kids = children(root);
        assert_eq!(kids.len(), 1, "centered title only");
        with_doc(|d| {
            let node = &d.nodes[root];
            assert_eq!(node.computed.border_left_width, 0.0);
            assert_eq!(node.computed.radius_top_left, CARD_RADIUS);
            assert_eq!(node.computed.background, ACCENT_QUIET);
        });
        assert!(
            !texts().iter().any(|text| text == "これは出てはいけない"),
            "the anchor must not show an excerpt"
        );
    }

    #[test]
    fn a_grid_wraps_after_the_six_columns_of_a_full_width_window() {
        let cards = (0..7)
            .map(|index| card(&format!("Card {index}"), ""))
            .collect();
        let _ui = mount(cards);
        let first = card_root("Card 0");
        let seventh = card_root("Card 6");
        assert_eq!(
            top(seventh),
            top(first) + CARD_HEIGHT as i32 + ROW_GAP as i32,
            "the seventh card starts a second row"
        );
    }

    #[test]
    fn a_grid_centers_its_columns_and_keeps_partial_rows_left_aligned() {
        let cards: Vec<Card> = (0..2)
            .map(|index| card(&format!("Card {index}"), ""))
            .collect();
        let mut ui = Ui::new(move || card_grid(cards.clone(), |_| {}));
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1600, 900),
            scale: Scale::ONE,
        });
        ui.update();
        ui.update();

        let first = card_root("Card 0");
        let second = card_root("Card 1");
        assert_eq!(grid_width(6), 1400.0);
        assert_eq!(left(first), 100, "the 1400px grid is centered in 1600px");
        assert_eq!(
            left(second),
            100 + CARD_WIDTH as i32 + COLUMN_GAP as i32,
            "a partial row stays left-aligned inside the centered grid"
        );
    }

    #[test]
    fn a_link_region_centers_its_grid_like_the_home() {
        let rows = LinkRows {
            top: vec![page("t", "Top")],
            rows: vec![TwoHopRow {
                anchor: page("via", "Via"),
                children: vec![page("c", "Child")],
            }],
        };
        let mut ui = Ui::new(move || {
            let rows = rows.clone();
            link_region(move || rows.clone(), |_, _| {})
        });
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1600, 900),
            scale: Scale::ONE,
        });
        ui.update();
        ui.update();
        let top = card_root("Top");
        let anchor = card_root("Via");
        let child = card_root("Child");
        assert_eq!(left(top), 100, "the link grid centers in the window");
        assert_eq!(left(anchor), left(top));
        assert!(left(child) > left(anchor));
    }

    #[test]
    fn column_count_caps_at_six_and_drops_when_narrow() {
        assert_eq!(column_count(1440.0), 6);
        assert_eq!(column_count(4000.0), 6);
        assert_eq!(column_count(1200.0), 4);
        assert_eq!(column_count(700.0), 2);
        assert_eq!(column_count(200.0), 1);
        assert_eq!(column_count(0.0), 1);
    }

    #[test]
    fn dedup_merges_mutual_links() {
        let direct = vec![page("a", "A"), page("b", "B")];
        let backlinks = vec![page("b", "B"), page("c", "C")];
        let rows = dedupe_links(&direct, &backlinks, &[]);
        let ids: Vec<&str> = rows.top.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
        assert!(rows.rows.is_empty());
    }

    #[test]
    fn dedup_keeps_an_anchor_that_is_also_a_direct_link_in_the_top_row() {
        let direct = vec![page("a", "A"), page("via", "Via")];
        let two_hop = vec![TwoHopRow {
            anchor: page("via", "Via"),
            children: vec![page("child", "Child")],
        }];
        let rows = dedupe_links(&direct, &[], &two_hop);
        let ids: Vec<&str> = rows.top.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "via"]);
        assert_eq!(rows.rows[0].anchor.id, "via");
    }

    #[test]
    fn dedup_keeps_top_row_pages_out_of_the_children() {
        let direct = vec![page("a", "A")];
        let two_hop = vec![TwoHopRow {
            anchor: page("via", "Via"),
            children: vec![page("a", "A"), page("b", "B")],
        }];
        let rows = dedupe_links(&direct, &[], &two_hop);
        let ids: Vec<&str> = rows.rows[0]
            .children
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ids, vec!["b"]);
    }

    #[test]
    fn dedup_drops_a_repeated_child() {
        let two_hop = vec![TwoHopRow {
            anchor: page("via", "Via"),
            children: vec![page("b", "B"), page("b", "B")],
        }];
        let rows = dedupe_links(&[], &[], &two_hop);
        assert_eq!(rows.rows[0].children.len(), 1);
    }

    #[test]
    fn dedup_keeps_anchors_out_of_other_rows_children() {
        let two_hop = vec![
            TwoHopRow {
                anchor: page("via", "Via"),
                children: vec![page("other-via", "Other Via"), page("b", "B")],
            },
            TwoHopRow {
                anchor: page("other-via", "Other Via"),
                children: vec![page("c", "C")],
            },
        ];
        let rows = dedupe_links(&[], &[], &two_hop);
        assert_eq!(
            rows.rows[0]
                .children
                .iter()
                .map(|page| page.id.as_str())
                .collect::<Vec<_>>(),
            vec!["b"],
            "another row's anchor is not repeated as a child"
        );
        assert_eq!(rows.rows[1].children[0].id, "c");
        assert_eq!(rows.rows.len(), 2);
    }

    #[test]
    fn dedup_drops_a_row_with_no_children_and_keeps_its_anchor_in_top() {
        let direct = vec![page("a", "A"), page("via", "Via")];
        let two_hop = vec![TwoHopRow {
            anchor: page("via", "Via"),
            children: vec![page("a", "A"), page("via", "Via")],
        }];
        let rows = dedupe_links(&direct, &[], &two_hop);
        assert!(rows.rows.is_empty(), "a row with no children is dropped");
        assert_eq!(
            rows.top
                .iter()
                .map(|page| page.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "via"],
            "the via is a direct link, so it stays in the top row"
        );
    }

    #[test]
    fn card_clicks_report_the_modifier_gesture() {
        let opened = Rc::new(RefCell::new(Vec::new()));
        let sink = opened.clone();
        let mut ui = Ui::new(move || {
            let sink = sink.clone();
            card_grid_with_gesture(
                || vec![card("Alpha", "")],
                move |index, gesture| sink.borrow_mut().push((index, gesture)),
            )
        });
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1440, 900),
            scale: Scale::ONE,
        });
        ui.update();
        ui.update();

        let card_node = card_root("Alpha");
        click_with(&mut ui, card_node, Modifiers::default());
        click_with(&mut ui, card_node, Modifiers::PRIMARY);
        click_with(&mut ui, card_node, Modifiers::PRIMARY.with_shift());
        click_with(&mut ui, card_node, Modifiers::default().with_shift());
        click_button(
            &mut ui,
            card_node,
            PointerButton::Middle,
            Modifiers::default(),
        );

        assert_eq!(
            *opened.borrow(),
            vec![
                (0, LinkGesture::Current),
                (0, LinkGesture::Background),
                (0, LinkGesture::NewTab),
                (0, LinkGesture::SendToWindow),
                (0, LinkGesture::Background),
            ]
        );
    }

    #[test]
    fn a_middle_click_on_a_card_keeps_focus_and_opens_a_background_tab() {
        let opened = Rc::new(RefCell::new(Vec::new()));
        let sink = opened.clone();
        let control_ref = node_ref();
        let mut ui = Ui::new(move || {
            let sink = sink.clone();
            div()
                .w_full()
                .h_full()
                .flex()
                .flex_col()
                .child(div().size(40.0_f32).focusable().node_ref(control_ref))
                .child(card_grid_with_gesture(
                    || vec![card("Alpha", "")],
                    move |index, gesture| sink.borrow_mut().push((index, gesture)),
                ))
        });
        ui.handle_event(WindowEvent::Resized {
            size: SizeI::new(1440, 900),
            scale: Scale::ONE,
        });
        ui.update();
        ui.update();
        let control = control_ref.get().expect("focusable control");
        control_ref.focus();
        ui.update();
        assert_eq!(with_doc(|d| d.state.focused), Some(control));

        let card_node = card_root("Alpha");
        click_button(
            &mut ui,
            card_node,
            PointerButton::Middle,
            Modifiers::default(),
        );

        assert_eq!(
            with_doc(|d| d.state.focused),
            Some(control),
            "a middle click on a card must not move or clear focus"
        );
        assert_eq!(opened.borrow().as_slice(), &[(0, LinkGesture::Background)]);
    }

    #[test]
    fn two_hop_anchor_and_children_wrap_as_one_grid_from_the_left_edge() {
        let children: Vec<PageCard> = (0..7)
            .map(|index| page(&format!("c{index}"), &format!("Child {index}")))
            .collect();
        let rows = LinkRows {
            top: vec![page("t", "Top")],
            rows: vec![TwoHopRow {
                anchor: page("via", "Via"),
                children,
            }],
        };
        let _ui = mount_region(rows, |_, _| {});

        let top_card = card_root("Top");
        let anchor = card_root("Via");
        let first_child = card_root("Child 0");
        let fifth_child = card_root("Child 4");
        let sixth_child = card_root("Child 5");
        let seventh_child = card_root("Child 6");

        assert_eq!(left(anchor), left(top_card));
        assert_eq!(
            top(anchor),
            top(top_card) + CARD_HEIGHT as i32 + GROUP_GAP as i32,
            "the 2-hop group is separated from the top links by the wider group gap"
        );
        assert!(left(first_child) > left(anchor));
        assert_eq!(
            top(fifth_child),
            top(anchor),
            "the anchor and five children fill line 1"
        );
        assert_eq!(
            top(sixth_child),
            top(anchor) + CARD_HEIGHT as i32 + ROW_GAP as i32,
            "the sixth child starts the wrapped line"
        );
        assert_eq!(
            left(sixth_child),
            left(anchor),
            "the wrapped line starts at the grid's left edge"
        );
        assert_eq!(
            left(seventh_child),
            left(anchor) + CARD_WIDTH as i32 + COLUMN_GAP as i32
        );
        assert_eq!(top(seventh_child), top(sixth_child));
    }

    #[test]
    fn an_empty_link_region_renders_nothing() {
        let _ui = mount_region(
            LinkRows {
                top: Vec::new(),
                rows: Vec::new(),
            },
            |_, _| {},
        );
        assert!(texts().is_empty(), "{:?}", texts());
    }

    #[test]
    fn link_region_clicks_report_the_page_id_and_gesture() {
        let opened = Rc::new(RefCell::new(Vec::new()));
        let sink = opened.clone();
        let rows = LinkRows {
            top: vec![page("top-page", "Top Page")],
            rows: vec![TwoHopRow {
                anchor: page("via-page", "Via Page"),
                children: vec![page("child-page", "Child Page")],
            }],
        };
        let mut ui = mount_region(rows, move |id, gesture| {
            sink.borrow_mut().push((id.to_owned(), gesture));
        });

        click_with(&mut ui, card_root("Top Page"), Modifiers::default());
        click_with(&mut ui, card_root("Via Page"), Modifiers::PRIMARY);
        click_with(
            &mut ui,
            card_root("Child Page"),
            Modifiers::default().with_shift(),
        );

        assert_eq!(
            *opened.borrow(),
            vec![
                ("top-page".to_owned(), LinkGesture::Current),
                ("via-page".to_owned(), LinkGesture::Background),
                ("child-page".to_owned(), LinkGesture::SendToWindow),
            ]
        );
    }

    #[test]
    fn an_image_card_uses_a_tall_contained_thumbnail_and_keeps_its_excerpt() {
        let bytes: Arc<[u8]> = Arc::from(vec![0u8; 1].into_boxed_slice());
        let _ui = mount(vec![Card {
            title: "写真".to_owned(),
            excerpt: "短い抜粋".to_owned(),
            image: Some(CardImage {
                id: Some("a-1".to_owned()),
                bytes: Some(bytes),
            }),
            anchor: false,
            missing: false,
        }]);
        let root = card_root("写真");
        let slot = children(root)[1];
        assert_eq!(height(slot), IMAGE_HEIGHT as i32);
        assert!(
            height(slot) >= 120,
            "the thumbnail band is tall enough to recognize the image"
        );
        let image = with_doc(|d| {
            let mut stack = vec![slot];
            while let Some(id) = stack.pop() {
                if matches!(d.nodes[id].kind, NodeKind::Image(_)) {
                    return id;
                }
                stack.extend(d.nodes[id].children.iter().copied());
            }
            panic!("the thumbnail image is drawn");
        });
        with_doc(|d| {
            assert_eq!(
                d.nodes[image].computed.object_fit,
                ObjectFit::Contain,
                "the whole thumbnail is shown instead of a centered cover crop"
            );
        });
        assert!(
            texts().iter().any(|text| text == "短い抜粋"),
            "the excerpt stays visible"
        );
    }

    #[test]
    fn a_missing_card_has_no_sub_label_and_keeps_only_its_title() {
        let _ui = mount(vec![Card {
            title: "新しい項目".to_owned(),
            excerpt: String::new(),
            image: None,
            anchor: false,
            missing: true,
        }]);
        let root = card_root("新しい項目");
        assert_eq!(children(root).len(), 1, "the title is the whole card");
        assert!(
            !texts().iter().any(|text| text == "未作成"),
            "missing cards are distinguished by title colour alone"
        );
        let title = find_text("新しい項目");
        with_doc(|d| {
            assert_eq!(d.nodes[title].computed.color, MISSING);
        });
    }

    #[test]
    fn a_scrapbox_excerpt_keeps_bullets_indent_newlines_and_six_line_cap() {
        let _ui = mount(vec![card(
            "スクラップ",
            "- 親項目\n  - 子項目\n    - 孫項目\n通常段落\n- 二つ目\n- 三つ目\n- 六つ目\n- 七つ目",
        )]);
        let texts = texts();
        for expected in ["親項目", "子項目", "孫項目", "通常段落", "二つ目", "三つ目"]
        {
            assert!(
                texts.iter().any(|text| text == expected),
                "missing {expected}: {texts:?}"
            );
        }
        assert!(
            !texts
                .iter()
                .any(|text| text == "六つ目" || text == "七つ目"),
            "the card uses at most six source lines: {texts:?}"
        );
        assert_eq!(
            texts.iter().filter(|text| text.as_str() == "•").count(),
            5,
            "each bullet line gets one quiet marker"
        );
        let x_of = |label: &str| {
            let node = find_text(label);
            with_doc(|d| d.window_rect(node).expect("laid out").x)
        };
        assert_eq!(x_of("子項目") - x_of("親項目"), 9);
        assert_eq!(x_of("孫項目") - x_of("子項目"), 9);
        assert!(
            x_of("通常段落") < x_of("親項目"),
            "plain prose has no marker or indentation"
        );
        let label_node = find_text("親項目");
        let bullet = with_doc(|d| {
            let parent = d.nodes[label_node].parent.expect("row");
            d.nodes[parent]
                .children
                .first()
                .copied()
                .expect("bullet glyph")
        });
        with_doc(|d| {
            assert_eq!(
                d.nodes[bullet].computed.color, TEXT_FAINT,
                "the bullet uses the quiet text-faint tone"
            );
        });
    }

    #[test]
    fn card_tasks_render_quiet_checkboxes_and_drop_the_source_markers() {
        let _ui = mount(vec![card("タスク", "- [ ] todo\n- [x] done\n- plain")]);
        let all = texts();
        for expected in ["todo", "done", "plain"] {
            assert!(all.iter().any(|text| text == expected), "{all:?}");
        }
        assert!(
            !all.iter()
                .any(|text| text.contains("[ ]") || text.contains("[x]")),
            "the checkbox marker is removed from the line text: {all:?}"
        );
        assert_eq!(
            all.iter().filter(|text| text.as_str() == "•").count(),
            1,
            "only the plain bullet keeps the bullet dot"
        );
        let task_box = |label: &str| {
            let text = find_text(label);
            let row = with_doc(|d| d.nodes[text].parent.expect("task row"));
            let slot = children(row)[0];
            children(slot)[0]
        };
        let unchecked = task_box("todo");
        let checked = task_box("done");
        let todo = find_text("todo");
        let done = find_text("done");
        let rect = |id| {
            with_doc(|d| {
                let r = d.window_rect(id).expect("laid out");
                (r.x, r.y, r.width, r.height)
            })
        };
        with_doc(|d| {
            let node = &d.nodes[unchecked];
            assert_eq!(
                node.computed.border_color, CONTROL_BORDER,
                "the open task draws a quiet outline"
            );
            assert_eq!(node.computed.border_left_width, 1.0);
            assert!(node.computed.background.is_transparent());
            assert_eq!(node.computed.radius_top_left, RADIUS_ROUND);
        });
        with_doc(|d| {
            let node = &d.nodes[checked];
            assert_eq!(
                node.computed.background, ACCENT,
                "the completed task uses the accent face"
            );
            assert_eq!(node.computed.radius_top_left, RADIUS_ROUND);
            let check = d
                .nodes
                .iter()
                .filter_map(|(_, node)| match &node.kind {
                    NodeKind::Text(text) if text.text == icons::CHECK.ch.to_string() => {
                        Some(node.computed.color)
                    }
                    _ => None,
                })
                .next();
            assert_eq!(check, Some(BG), "the completed task draws its check");
        });
        let box_rect = rect(unchecked);
        let checked_rect = rect(checked);
        assert_eq!((box_rect.2, box_rect.3), (12, 12), "12px check box");
        assert_eq!(
            (checked_rect.2, checked_rect.3),
            (12, 12),
            "the completed box keeps the same size"
        );
        let todo_rect = rect(todo);
        let gap = todo_rect.0 - (box_rect.0 + box_rect.2);
        assert!(
            (gap - 6).abs() <= 1,
            "the checkbox sits 6px before the text: {gap}"
        );
        let box_center = box_rect.1 as f32 + box_rect.3 as f32 * 0.5;
        let text_center = todo_rect.1 as f32 + todo_rect.3 as f32 * 0.5;
        assert!(
            (box_center - text_center).abs() <= 1.5,
            "the box centers on the first text line: box {box_center}, text {text_center}"
        );
        with_doc(|d| {
            assert_eq!(
                d.nodes[todo].computed.color, TEXT_MUTED,
                "an open task keeps the normal excerpt tone"
            );
            assert_eq!(
                d.nodes[done].computed.color, TEXT_FAINT,
                "a completed task mutes its text"
            );
        });
    }

    #[test]
    fn a_long_bullet_hangs_under_its_text_column_without_ellipsis() {
        let long = "長い箇条書きの本文を何度も繰り返して必ず複数行へ折り返させる。".repeat(6);
        let excerpt = format!("- {long}");
        let _ui = mount(vec![card("折り返し", &excerpt)]);
        let node = find_text(&long);
        let rect = with_doc(|d| d.window_rect(node).expect("laid out"));
        let root = card_root("折り返し");
        let card_rect = with_doc(|d| d.window_rect(root).expect("card"));
        assert!(
            rect.height > (LINE_EXCERPT * EXCERPT_SIZE).ceil() as i32 + 2,
            "the long bullet wraps onto several lines: {rect:?}"
        );
        assert!(
            rect.x >= card_rect.x + CARD_PADDING as i32 + 12,
            "wrapped lines align under the bullet's text column: {rect:?}"
        );
        assert!(
            !texts().iter().any(|text| text.contains('…')),
            "no ellipsis is appended to a clipped excerpt"
        );
    }

    #[test]
    fn an_image_card_shrinks_the_band_for_long_excerpts_before_fading() {
        let bytes: Arc<[u8]> = Arc::from(vec![0u8; 1].into_boxed_slice());
        let excerpt = "- 一行目\n- 二行目\n- 三行目\n- 四行目\n- 五つ目";
        let _ui = mount(vec![Card {
            title: "画像付き".to_owned(),
            excerpt: excerpt.to_owned(),
            image: Some(CardImage {
                id: Some("a-1".to_owned()),
                bytes: Some(bytes),
            }),
            anchor: false,
            missing: false,
        }]);
        let root = card_root("画像付き");
        let slot = children(root)[1];
        let slot_height = height(slot);
        assert!(
            slot_height < IMAGE_HEIGHT as i32 && slot_height >= IMAGE_MIN_HEIGHT as i32,
            "the image band gives height back to the excerpt: {slot_height}"
        );
        for expected in ["一行目", "二行目", "三行目", "四行目", "五つ目"] {
            assert!(
                texts().iter().any(|text| text == expected),
                "missing {expected}"
            );
        }
        let fades = backend_fade_nodes(root);
        assert_eq!(
            fades.len(),
            1,
            "the remaining excerpt overflow fades at the bottom"
        );
    }
}
