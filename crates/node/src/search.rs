//! Standard Search matching, ranking, excerpts, and fixed-result pages.

use crate::{
    Error,
    access::{Grants, authenticate},
    application::Host,
    storage::{Store, Transaction, read_content_graph},
};
use harmion_domain::{AttributeValue, Content, ContentId};
use harmion_protocol::{
    AppId, MAX_APP_RESPONSE_BYTES,
    query::Condition,
    search::{
        MAX_SEARCH_FIELDS, MAX_SEARCH_PAGE_ITEMS, MAX_SEARCH_TERMS, MAX_SEARCH_TEXT_BYTES,
        SearchCursor, SearchField, SearchItem, SearchItemField,
    },
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

pub const SEARCH_TTL_MICROS: i64 = 5 * 60 * 1_000_000;
pub const MAX_ACTIVE_SEARCHES: u32 = 64;
pub const MAX_SEARCH_RESULTS: u32 = 1_000_000;
/// Upper bound on candidate verification work per search. Text length times
/// term character count approximates edit-distance DP cells.
pub const MAX_SEARCH_WORK: u64 = 50_000_000;
const EXCERPT_BEFORE: usize = 40;
const EXCERPT_LENGTH: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchQuery {
    pub terms: Vec<String>,
    pub fields: Vec<SearchField>,
    pub condition: Condition,
}

/// Process-local fixed search results and cursors. Search queries and
/// result sets are deliberately not persisted in SQLite.
#[derive(Default)]
pub struct Sessions {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    sessions: HashMap<[u8; 32], Session>,
    cursors: HashMap<[u8; 32], ([u8; 32], u32)>,
}

struct Session {
    app: AppId,
    expires_at: i64,
    terms: Vec<String>,
    fields: Vec<SearchField>,
    results: Vec<ContentId>,
    cursors: BTreeMap<u32, SearchCursor>,
}

impl State {
    fn purge(&mut self, now: i64) {
        let expired: Vec<[u8; 32]> = self
            .sessions
            .iter()
            .filter(|(_, session)| session.expires_at <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            if let Some(session) = self.sessions.remove(&id) {
                for cursor in session.cursors.values() {
                    self.cursors.remove(&cursor.0);
                }
            }
        }
    }
}

/// Both search budgets are per App (AU-29): one App's fixed-result sets cannot
/// consume the sessions or result slots another App needs. Memory therefore
/// scales with the number of owner-managed Apps, not with one App's usage.
fn has_capacity(state: &State, app: AppId, new_results: usize) -> bool {
    let sessions = state.sessions.values().filter(|session| session.app == app);
    let count = sessions.clone().count();
    let results: usize = sessions.map(|session| session.results.len()).sum();
    count < MAX_ACTIVE_SEARCHES as usize
        && results.saturating_add(new_results) <= MAX_SEARCH_RESULTS as usize
}

impl Sessions {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, Error> {
        self.state
            .lock()
            .map_err(|_| Error::Storage("search sessions poisoned".into()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentScore {
    /// Per requested field, in order: `(exact terms, typo terms)`.
    pub fields: Vec<(u32, u32)>,
    pub occurrences: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPage {
    pub items: Vec<SearchItem>,
    pub next: Option<SearchCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionField {
    pub field: SearchField,
    /// Index among the string elements of an array attribute; zero otherwise.
    pub element: u32,
    pub normalized: String,
}

pub fn normalize(text: &str) -> String {
    text.nfkc()
        .collect::<String>()
        .case_fold()
        .collect::<String>()
}

pub fn parse_query(
    text: &str,
    fields: Option<&[SearchField]>,
    condition: &Condition,
) -> Result<SearchQuery, Error> {
    let normalized = normalize(text);
    if normalized.len() > MAX_SEARCH_TEXT_BYTES {
        return Err(Error::InvalidRequest);
    }
    let mut terms: Vec<String> = Vec::new();
    let mut seen_terms = HashSet::new();
    for term in normalized.split_whitespace() {
        if seen_terms.insert(term.to_owned()) {
            terms.push(term.to_owned());
        }
    }
    if terms.is_empty() || terms.len() > MAX_SEARCH_TERMS {
        return Err(Error::InvalidRequest);
    }
    let fields = match fields {
        None => vec![SearchField::Body],
        Some(fields) => {
            if fields.is_empty() {
                return Err(Error::InvalidRequest);
            }
            let mut unique: Vec<SearchField> = Vec::new();
            let mut seen = HashSet::new();
            for field in fields {
                if let SearchField::Attribute { namespace, key } = field
                    && (namespace.is_empty() || key.is_empty())
                {
                    return Err(Error::InvalidRequest);
                }
                if seen.insert(field.clone()) {
                    unique.push(field.clone());
                }
            }
            if unique.len() > MAX_SEARCH_FIELDS {
                return Err(Error::InvalidRequest);
            }
            unique
        }
    };
    Ok(SearchQuery {
        terms,
        fields,
        condition: condition.clone(),
    })
}

/// Normalized text values written to the derived search index for one Content.
pub fn projection_values(content: &Content) -> Vec<ProjectionField> {
    let mut output = Vec::new();
    let body = normalize(&content.body);
    if !body.is_empty() {
        output.push(ProjectionField {
            field: SearchField::Body,
            element: 0,
            normalized: body,
        });
    }
    for (key, value) in &content.attributes {
        let field = SearchField::Attribute {
            namespace: key.namespace.clone(),
            key: key.key.clone(),
        };
        match value {
            AttributeValue::String(text) => {
                let normalized = normalize(text);
                if !normalized.is_empty() {
                    output.push(ProjectionField {
                        field,
                        element: 0,
                        normalized,
                    });
                }
            }
            AttributeValue::Array(values) => {
                let mut element = 0u32;
                for value in values {
                    if let AttributeValue::String(text) = value {
                        let normalized = normalize(text);
                        if !normalized.is_empty() {
                            output.push(ProjectionField {
                                field: field.clone(),
                                element,
                                normalized,
                            });
                        }
                        element += 1;
                    }
                }
            }
            _ => {}
        }
    }
    output
}

/// Returns whether `value` contains a substring within the typo edit limit of
/// `term`. Exact matches also return true; callers that need the distinction
/// use `classify_match` or check exact occurrences first.
pub fn typo_matches_value(term: &str, value: &str) -> bool {
    let term_chars: Vec<char> = term.chars().collect();
    let limit = max_edits(term_chars.len());
    if limit == 0 {
        return false;
    }
    let value_chars: Vec<char> = value.chars().collect();
    typo_matches(&term_chars, &value_chars, limit)
}

/// Classifies one term against one normalized field value.
///
/// Returns `(is_exact, occurrences)`. Exact matches are counted as
/// non-overlapping occurrences; a typo match counts as one.
pub fn classify_match(term: &str, value: &str) -> Option<(bool, u32)> {
    let exact = value.matches(term).count() as u32;
    if exact > 0 {
        return Some((true, exact));
    }
    let term_chars: Vec<char> = term.chars().collect();
    let limit = max_edits(term_chars.len());
    if limit == 0 {
        return None;
    }
    let value_chars: Vec<char> = value.chars().collect();
    if typo_matches(&term_chars, &value_chars, limit) {
        Some((false, 1))
    } else {
        None
    }
}

/// Returns the score when every term matches at least one requested field.
/// Reference implementation used by tests; the SQLite path scores from the
/// inverted index and verifies candidate values with `classify_match`.
pub fn score_content(
    terms: &[String],
    fields: &[SearchField],
    values: &[Vec<String>],
) -> Option<ContentScore> {
    debug_assert_eq!(fields.len(), values.len());
    let mut counts = vec![(0u32, 0u32); fields.len()];
    let mut occurrences = 0u32;
    for term in terms {
        let mut matched = false;
        for (index, field_values) in values.iter().enumerate() {
            let mut exact = 0u32;
            let mut typo = false;
            for value in field_values {
                match classify_match(term, value) {
                    Some((true, count)) => exact += count,
                    Some((false, _)) => typo = true,
                    None => {}
                }
            }
            if exact > 0 {
                counts[index].0 += 1;
                occurrences = occurrences.saturating_add(exact);
                matched = true;
            } else if typo {
                counts[index].1 += 1;
                occurrences = occurrences.saturating_add(1);
                matched = true;
            }
        }
        if !matched {
            return None;
        }
    }
    Some(ContentScore {
        fields: counts,
        occurrences,
    })
}

/// Orders two search results: higher score first, then newer, then Content ID.
pub fn rank_order(
    score_a: &ContentScore,
    edited_a: i64,
    id_a: ContentId,
    score_b: &ContentScore,
    edited_b: i64,
    id_b: ContentId,
) -> Ordering {
    for (a, b) in score_a.fields.iter().zip(&score_b.fields) {
        let ordering = b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1));
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    score_b
        .occurrences
        .cmp(&score_a.occurrences)
        .then_with(|| edited_b.cmp(&edited_a))
        .then_with(|| id_a.0.cmp(&id_b.0))
}

/// Visible string values for one search field, preserving array element order.
pub fn field_strings<'a>(content: &'a Content, field: &SearchField) -> Vec<&'a str> {
    match field {
        SearchField::Body => vec![content.body.as_str()],
        SearchField::Attribute { namespace, key } => content
            .attributes
            .iter()
            .find(|(key_ref, _)| key_ref.namespace == *namespace && key_ref.key == *key)
            .map(|(_, value)| match value {
                AttributeValue::String(text) => vec![text.as_str()],
                AttributeValue::Array(values) => values
                    .iter()
                    .filter_map(|value| match value {
                        AttributeValue::String(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            })
            .unwrap_or_default(),
    }
}

struct PageBudget {
    work: u64,
    limit: Option<u64>,
}

impl PageBudget {
    fn unlimited() -> Self {
        Self {
            work: 0,
            limit: None,
        }
    }

    fn bounded() -> Self {
        Self {
            work: 0,
            limit: Some(MAX_SEARCH_WORK),
        }
    }

    fn charge(&mut self, units: u64) -> Result<(), Error> {
        self.work = self.work.saturating_add(units);
        if self.limit.is_some_and(|limit| self.work > limit) {
            Err(Error::SearchTooBroad)
        } else {
            Ok(())
        }
    }
}

struct TermMatcher {
    term: String,
    term_chars: Vec<char>,
    limit: usize,
    unigram_subset: Option<(Vec<char>, usize)>,
    bigrams: HashSet<(char, char)>,
}

impl TermMatcher {
    fn new(term: &str) -> Self {
        let term_chars: Vec<char> = term.chars().collect();
        let limit = max_edits(term_chars.len());
        let mut distinct = Vec::new();
        for c in &term_chars {
            if !distinct.contains(c) {
                distinct.push(*c);
            }
        }
        let unigram_subset = if limit > 0 && matches!(term_chars.len(), 3 | 4 | 7) {
            distinct.sort_unstable();
            let keep = distinct
                .len()
                .saturating_sub(limit)
                .max(1)
                .min(distinct.len());
            Some((distinct, keep))
        } else {
            None
        };
        let mut bigrams = HashSet::new();
        if limit > 0 && unigram_subset.is_none() {
            for pair in term_chars.windows(2) {
                bigrams.insert((pair[0], pair[1]));
            }
        }
        Self {
            term: term.to_owned(),
            term_chars,
            limit,
            unigram_subset,
            bigrams,
        }
    }

    /// Cheap necessary condition for a typo match. It is a superset filter: a
    /// value that fails this can never match within the edit limit.
    fn could_typo_match(&self, value: &str) -> bool {
        if let Some((distinct, keep)) = &self.unigram_subset {
            let mut mask = 0u32;
            for c in value.chars() {
                if let Ok(position) = distinct.binary_search(&c) {
                    mask |= 1 << position;
                    if mask.count_ones() as usize >= *keep {
                        return true;
                    }
                }
            }
            false
        } else {
            let mut previous = None;
            for c in value.chars() {
                if let Some(prev) = previous
                    && self.bigrams.contains(&(prev, c))
                {
                    return true;
                }
                previous = Some(c);
            }
            false
        }
    }
}

pub fn content_item(content: &Content, terms: &[String], fields: &[SearchField]) -> SearchItem {
    let matchers: Vec<TermMatcher> = terms.iter().map(|term| TermMatcher::new(term)).collect();
    let mut work = PageBudget::unlimited();
    content_item_with_budget(content, fields, &matchers, &mut work)
        .expect("an unbounded page budget cannot fail")
}

fn content_item_with_budget(
    content: &Content,
    fields: &[SearchField],
    matchers: &[TermMatcher],
    work: &mut PageBudget,
) -> Result<SearchItem, Error> {
    let fields = fields
        .iter()
        .map(|field| field_item(content, field, matchers, work))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SearchItem {
        id: content.id,
        fields,
    })
}

fn field_item(
    content: &Content,
    field: &SearchField,
    matchers: &[TermMatcher],
    work: &mut PageBudget,
) -> Result<SearchItemField, Error> {
    let values = field_strings(content, field);
    if values.is_empty() {
        return Ok(SearchItemField {
            field: field.clone(),
            matched: false,
            excerpt: None,
        });
    }
    let mut matched = false;
    let mut best: Option<(String, bool)> = None;
    'values: for value in &values {
        let normalized = normalize(value);
        let value_chars = normalized.chars().count() as u64;
        let mut value_chars_cache: Option<Vec<char>> = None;
        for matcher in matchers {
            work.charge(value_chars)?;
            if let Some(start) = normalized.find(matcher.term.as_str()) {
                matched = true;
                work.charge(value_chars.saturating_mul(3))?;
                let excerpt =
                    matched_excerpt(value, &normalized, start, start + matcher.term.len());
                if best.as_ref().is_none_or(|(_, exact)| !*exact) {
                    best = Some((excerpt, true));
                }
                break 'values;
            }
            if matcher.limit == 0 {
                continue;
            }
            work.charge(value_chars)?;
            if !matcher.could_typo_match(&normalized) {
                continue;
            }
            work.charge(value_chars.saturating_mul(matcher.term_chars.len() as u64))?;
            if value_chars_cache.is_none() {
                value_chars_cache = Some(normalized.chars().collect());
            }
            let chars = value_chars_cache.as_ref().expect("cache was just filled");
            if let Some((start, end)) = typo_range_chars(&matcher.term_chars, chars, matcher.limit)
            {
                matched = true;
                if best.is_none() {
                    work.charge(value_chars.saturating_mul(3))?;
                    let start_byte = char_to_byte(&normalized, start);
                    let end_byte = char_to_byte(&normalized, end);
                    best = Some((
                        matched_excerpt(value, &normalized, start_byte, end_byte),
                        false,
                    ));
                }
            }
        }
    }
    let excerpt = if matched {
        best.map(|(text, _)| text)
    } else {
        Some(leading_excerpt(values[0]))
    };
    Ok(SearchItemField {
        field: field.clone(),
        matched,
        excerpt,
    })
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

fn matched_excerpt(
    value: &str,
    normalized: &str,
    normalized_start: usize,
    normalized_end: usize,
) -> String {
    let map = NormalizedMap::new(value, normalized);
    let Some((match_start, _match_end)) = map.original_range(normalized_start, normalized_end)
    else {
        return leading_excerpt(value);
    };
    let start_char = value[..match_start].chars().count();
    let begin = start_char.saturating_sub(EXCERPT_BEFORE);
    let end = begin + EXCERPT_LENGTH;
    slice_chars(value, begin, end)
}

fn leading_excerpt(value: &str) -> String {
    slice_chars(value, 0, value.chars().count().min(EXCERPT_LENGTH))
}

fn slice_chars(value: &str, begin: usize, end: usize) -> String {
    if end <= begin {
        return String::new();
    }
    let mut out = String::new();
    if begin > 0 {
        out.push('…');
    }
    let mut truncated = false;
    for (index, c) in value.chars().enumerate() {
        if index >= end {
            truncated = true;
            break;
        }
        if index >= begin {
            out.push(c);
        }
    }
    if truncated {
        out.push('…');
    }
    out
}

pub fn max_edits(length: usize) -> usize {
    if length < 3 {
        0
    } else if length <= 6 {
        1
    } else {
        2
    }
}

fn typo_matches(term: &[char], value: &[char], limit: usize) -> bool {
    if limit == 0 || term.is_empty() || value.is_empty() {
        return false;
    }
    let n = value.len();
    let mut prev2 = vec![0usize; n + 1];
    let mut prev1 = vec![0usize; n + 1];
    let mut cur = vec![0usize; n + 1];
    for i in 1..=term.len() {
        cur[0] = i;
        for j in 1..=n {
            let cost = usize::from(term[i - 1] != value[j - 1]);
            let mut v = (prev1[j] + 1).min(cur[j - 1] + 1).min(prev1[j - 1] + cost);
            if i > 1 && j > 1 && term[i - 1] == value[j - 2] && term[i - 2] == value[j - 1] {
                v = v.min(prev2[j - 2] + 1);
            }
            cur[j] = v;
        }
        std::mem::swap(&mut prev2, &mut prev1);
        std::mem::swap(&mut prev1, &mut cur);
    }
    prev1[1..].iter().any(|&distance| distance <= limit)
}

fn typo_range_chars(term: &[char], value: &[char], limit: usize) -> Option<(usize, usize)> {
    if limit == 0 || term.is_empty() || value.is_empty() {
        return None;
    }
    let n = value.len();
    let mut prev2 = vec![0usize; n + 1];
    let mut prev1 = vec![0usize; n + 1];
    let mut cur = vec![0usize; n + 1];
    let mut end = None;
    for i in 1..=term.len() {
        cur[0] = i;
        for j in 1..=n {
            let cost = usize::from(term[i - 1] != value[j - 1]);
            let mut v = (prev1[j] + 1).min(cur[j - 1] + 1).min(prev1[j - 1] + cost);
            if i > 1 && j > 1 && term[i - 1] == value[j - 2] && term[i - 2] == value[j - 1] {
                v = v.min(prev2[j - 2] + 1);
            }
            cur[j] = v;
        }
        std::mem::swap(&mut prev2, &mut prev1);
        std::mem::swap(&mut prev1, &mut cur);
        if i == term.len() {
            end = prev1[1..]
                .iter()
                .position(|&distance| distance <= limit)
                .map(|index| index + 1);
        }
    }
    let end = end?;
    let window_start = end.saturating_sub(term.len() + limit);
    let window = &value[window_start..end];
    let m = window.len();
    let mut dp = vec![vec![0usize; m + 1]; term.len() + 1];
    for i in 1..=term.len() {
        dp[i][0] = i;
        for j in 1..=m {
            let cost = usize::from(term[i - 1] != window[j - 1]);
            let mut v = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && term[i - 1] == window[j - 2] && term[i - 2] == window[j - 1] {
                v = v.min(dp[i - 2][j - 2] + 1);
            }
            dp[i][j] = v;
        }
    }
    if dp[term.len()][m] > limit {
        return None;
    }
    let mut i = term.len();
    let mut j = m;
    while i > 0 {
        if j == 0 {
            i -= 1;
            continue;
        }
        let cost = usize::from(term[i - 1] != window[j - 1]);
        if dp[i][j] == dp[i - 1][j - 1] + cost {
            i -= 1;
            j -= 1;
        } else if i > 1
            && j > 1
            && term[i - 1] == window[j - 2]
            && term[i - 2] == window[j - 1]
            && dp[i][j] == dp[i - 2][j - 2] + 1
        {
            i -= 2;
            j -= 2;
        } else if dp[i][j] == dp[i - 1][j] + 1 {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    Some((window_start + j, end))
}

struct NormalizedSegment {
    normalized_start: usize,
    normalized_end: usize,
    original_start: usize,
    original_end: usize,
}

/// Maps normalized byte ranges back to original character boundaries.
struct NormalizedMap {
    segments: Vec<NormalizedSegment>,
}

impl NormalizedMap {
    fn new(original: &str, normalized: &str) -> Self {
        const MAX_WINDOW: usize = 8;
        let bounds: Vec<usize> = original
            .char_indices()
            .map(|(byte, _)| byte)
            .chain(std::iter::once(original.len()))
            .collect();
        let mut segments = Vec::new();
        let mut out = 0;
        let mut index = 0;
        while index + 1 < bounds.len() && out < normalized.len() {
            let mut window = None;
            for take in 1..=MAX_WINDOW {
                if index + take >= bounds.len() {
                    break;
                }
                let piece = normalize(&original[bounds[index]..bounds[index + take]]);
                if normalized[out..].starts_with(&piece) {
                    window = Some((take, piece.len()));
                    break;
                }
            }
            let (take, length) = window.unwrap_or_else(|| {
                let piece = normalize(&original[bounds[index]..bounds[index + 1]]);
                let remaining = normalized.len() - out;
                let length = piece.len().min(remaining);
                let length = if normalized.is_char_boundary(out + length) {
                    length
                } else {
                    remaining
                };
                (1, length)
            });
            if length > 0 {
                segments.push(NormalizedSegment {
                    normalized_start: out,
                    normalized_end: out + length,
                    original_start: bounds[index],
                    original_end: bounds[index + take],
                });
            }
            out += length;
            index += take;
        }
        Self { segments }
    }

    fn original_range(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        if end <= start {
            return None;
        }
        let first = self.segment_at(start)?;
        let last = self.segment_at(end - 1)?;
        Some((first.original_start, last.original_end))
    }

    fn segment_at(&self, normalized: usize) -> Option<&NormalizedSegment> {
        let index = match self
            .segments
            .binary_search_by(|segment| segment.normalized_start.cmp(&normalized))
        {
            Ok(index) => index,
            Err(0) => return None,
            Err(index) => index - 1,
        };
        let segment = &self.segments[index];
        (normalized < segment.normalized_end).then_some(segment)
    }
}

fn validate_limit(limit: u32) -> Result<(), Error> {
    if (1..=MAX_SEARCH_PAGE_ITEMS).contains(&limit) {
        Ok(())
    } else {
        Err(Error::InvalidRequest)
    }
}

struct PageOutcome {
    items: Vec<SearchItem>,
    next_after: Option<u32>,
}

#[allow(clippy::too_many_arguments)]
pub fn start(
    sessions: &Sessions,
    store: &mut impl Store,
    host: &mut impl Host,
    credential: impl Into<crate::access::Actor>,
    text: &str,
    fields: Option<&[SearchField]>,
    condition: &Condition,
    limit: u32,
) -> Result<SearchPage, Error> {
    validate_limit(limit)?;
    let credential = credential.into();
    let query = parse_query(text, fields, condition)?;
    sessions.lock()?.purge(host.now_micros());
    let (app_id, expires_at, results, outcome) = store.transaction(|tx| {
        let now = host.now_micros();
        let app = authenticate(tx, credential, now)?.app;
        let read = app.grants.read.as_ref().ok_or(Error::Forbidden)?;
        let results = tx.search_ranked(&query, app.id, read)?;
        if results.len() > MAX_SEARCH_RESULTS as usize {
            return Err(Error::SearchCapacity);
        }
        let expires_at = now.saturating_add(SEARCH_TTL_MICROS).min(app.expires_at);
        let outcome = build_page(
            tx,
            &app.grants,
            &query.terms,
            &query.fields,
            &results,
            None,
            limit,
        )?;
        Ok((app.id, expires_at, results, outcome))
    })?;
    let Some(next_after) = outcome.next_after else {
        return Ok(SearchPage {
            items: outcome.items,
            next: None,
        });
    };
    let mut state = sessions.lock()?;
    state.purge(host.now_micros());
    if !has_capacity(&state, app_id, results.len()) {
        return Err(Error::SearchCapacity);
    }
    let session_id = host.random_bytes()?;
    let cursor = SearchCursor(host.random_bytes()?);
    let mut cursors = BTreeMap::new();
    cursors.insert(next_after, cursor);
    state.sessions.insert(
        session_id,
        Session {
            app: app_id,
            expires_at,
            terms: query.terms,
            fields: query.fields,
            results,
            cursors,
        },
    );
    state.cursors.insert(cursor.0, (session_id, next_after));
    Ok(SearchPage {
        items: outcome.items,
        next: Some(cursor),
    })
}

pub fn next(
    sessions: &Sessions,
    store: &mut impl Store,
    host: &mut impl Host,
    credential: impl Into<crate::access::Actor>,
    cursor: SearchCursor,
    limit: u32,
) -> Result<SearchPage, Error> {
    validate_limit(limit)?;
    let credential = credential.into();
    // Lock order contract: the sessions mutex is always taken before a store
    // transaction and never while one is held (`start` releases it before its
    // transaction). Keeping this order everywhere prevents an ABBA cycle; the
    // page below needs the frozen result set, so the lock spans the transaction.
    let mut state = sessions.lock()?;
    let (session_id, outcome) = store.transaction(|tx| {
        let now = host.now_micros();
        let app = authenticate(tx, credential, now)?.app;
        let (session_id, after) = *state.cursors.get(&cursor.0).ok_or(Error::SearchExpired)?;
        let session = state
            .sessions
            .get(&session_id)
            .ok_or(Error::SearchExpired)?;
        if app.id != session.app || session.expires_at <= now {
            return Err(Error::SearchExpired);
        }
        if app.grants.read.is_none() {
            return Err(Error::Forbidden);
        }
        let outcome = build_page(
            tx,
            &app.grants,
            &session.terms,
            &session.fields,
            &session.results,
            Some(after),
            limit,
        )?;
        Ok((session_id, outcome))
    })?;
    let next = match outcome.next_after {
        Some(next_after) => {
            let session = state
                .sessions
                .get_mut(&session_id)
                .ok_or(Error::SearchExpired)?;
            if let Some(existing) = session.cursors.get(&next_after) {
                Some(*existing)
            } else {
                let cursor = SearchCursor(host.random_bytes()?);
                session.cursors.insert(next_after, cursor);
                state.cursors.insert(cursor.0, (session_id, next_after));
                Some(cursor)
            }
        }
        None => None,
    };
    Ok(SearchPage {
        items: outcome.items,
        next,
    })
}

fn build_page(
    tx: &mut dyn Transaction,
    grants: &Grants,
    terms: &[String],
    fields: &[SearchField],
    results: &[ContentId],
    after: Option<u32>,
    limit: u32,
) -> Result<PageOutcome, Error> {
    let start = match after {
        Some(after) => usize::try_from(after)
            .ok()
            .and_then(|position| position.checked_add(1))
            .ok_or(Error::CorruptLog)?,
        None => 0,
    };
    let budget = MAX_APP_RESPONSE_BYTES.saturating_sub(512);
    let matchers: Vec<TermMatcher> = terms.iter().map(|term| TermMatcher::new(term)).collect();
    let mut page_work = PageBudget::bounded();
    let mut items = Vec::new();
    let mut used = 0usize;
    let mut consumed: Option<u32> = None;
    let mut index = start;
    let mut inspected = 0u32;
    let mut full = false;
    while index < results.len() && inspected < limit {
        let content_id = results[index];
        let position = u32::try_from(index).map_err(|_| Error::CorruptLog)?;
        let graph = read_content_graph(tx, content_id)?;
        let current = graph.snapshot(content_id).ok_or(Error::CorruptLog)?;
        if grants.can_read_snapshot(&current)
            && let Some(content) = current.visible_content()
        {
            let item = content_item_with_budget(content, fields, &matchers, &mut page_work)?;
            let size = harmion_protocol::search::item_size(&item).saturating_add(2);
            if used.saturating_add(size) > budget {
                if items.is_empty() {
                    return Err(Error::ResponseTooLarge);
                }
                full = true;
                break;
            }
            used = used.saturating_add(size);
            items.push(item);
        }
        consumed = Some(position);
        index += 1;
        inspected += 1;
    }
    let more = full || index < results.len();
    let next_after = if more {
        Some(consumed.ok_or(Error::CorruptLog)?)
    } else {
        None
    };
    Ok(PageOutcome { items, next_after })
}

#[cfg(test)]
mod tests;
