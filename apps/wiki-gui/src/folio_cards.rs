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
mod tests;
