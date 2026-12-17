//! SQLite projection and inverted-index query for the standard Search API.

use crate::{db, fixed, query};
use harmion_domain::{Content, ContentId};
use harmion_node::{
    Error,
    access::Filter,
    search::{self, ContentScore, SearchQuery, max_edits, rank_order},
};
use harmion_protocol::{AppId, search::SearchField};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub(super) const INDEX_VERSION: i64 = 3;

pub(super) fn initialize_fields(sql: &Connection) -> Result<(), Error> {
    sql.execute_batch(
        "CREATE TABLE IF NOT EXISTS search_index_meta (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            version INTEGER NOT NULL,
            field_rows INTEGER NOT NULL CHECK(field_rows>=0));
         CREATE TABLE IF NOT EXISTS search_fields (
            id INTEGER PRIMARY KEY,
            content BLOB NOT NULL REFERENCES search_contents(content) ON DELETE CASCADE,
            kind INTEGER NOT NULL CHECK(kind IN (0,1)),
            namespace TEXT NOT NULL,
            name TEXT NOT NULL,
            element INTEGER NOT NULL CHECK(element>=0),
            text TEXT NOT NULL,
            UNIQUE(content,kind,namespace,name,element));
         CREATE INDEX IF NOT EXISTS search_fields_field
            ON search_fields(kind,namespace,name,content);
         CREATE VIRTUAL TABLE IF NOT EXISTS search_field_grams USING fts5(
            grams, tokenize='unicode61', detail=none, columnsize=0);",
    )
    .map_err(db)?;
    sql.execute(
        "INSERT OR IGNORE INTO search_index_meta(singleton,version,field_rows)
         VALUES (1,?1,0)",
        [INDEX_VERSION],
    )
    .map_err(db)?;
    Ok(())
}

/// Drops every derived search table. Used when rebuilding from Content, so a
/// damaged or old-shape table is never partially repaired in place.
pub(super) fn drop_tables(sql: &Connection) -> Result<(), Error> {
    sql.execute_batch(
        "DROP TABLE IF EXISTS search_cursors;
         DROP TABLE IF EXISTS search_results;
         DROP TABLE IF EXISTS search_sessions;
         DROP TABLE IF EXISTS search_field_grams;
         DROP TABLE IF EXISTS search_fields;
         DROP TABLE IF EXISTS search_index_meta;",
    )
    .map_err(db)
}

/// Returns true for any missing, old-shape, corrupted, or inconsistent index.
/// Damage to derived data is never allowed to fail node startup.
pub(super) fn needs_rebuild(sql: &Connection) -> bool {
    let check = || -> rusqlite::Result<bool> {
        for table in ["search_fields", "search_field_grams", "search_index_meta"] {
            let exists: bool = sql.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |row| row.get(0),
            )?;
            if !exists {
                return Ok(true);
            }
        }
        for probe in [
            "SELECT id,content,kind,namespace,name,element,text FROM search_fields LIMIT 0",
            "SELECT version,field_rows FROM search_index_meta LIMIT 0",
            "SELECT rowid,grams FROM search_field_grams LIMIT 0",
        ] {
            if sql.prepare(probe).is_err() {
                return Ok(true);
            }
        }
        let fts_sql: Option<String> = sql
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='search_field_grams'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let Some(fts_sql) = fts_sql else {
            return Ok(true);
        };
        let schema = fts_sql.to_ascii_lowercase();
        if !schema.contains("detail=none")
            || !schema.contains("columnsize=0")
            || !schema.contains("unicode61")
        {
            return Ok(true);
        }
        let meta: Option<(i64, i64)> = sql
            .query_row(
                "SELECT version,field_rows FROM search_index_meta WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((version, field_rows)) = meta else {
            return Ok(true);
        };
        if version != INDEX_VERSION {
            return Ok(true);
        }
        let fields: i64 =
            sql.query_row("SELECT COUNT(*) FROM search_fields", [], |row| row.get(0))?;
        let grams: i64 = sql.query_row("SELECT COUNT(*) FROM search_field_grams", [], |row| {
            row.get(0)
        })?;
        Ok(fields != field_rows || grams != field_rows)
    };
    check().unwrap_or(true)
}

/// Replaces the derived search fields for one visible Content.
pub(super) fn write_fields(sql: &Connection, content: &Content) -> Result<(), Error> {
    let id = content.id.0;
    let mut field_statement = sql
        .prepare_cached(
            "INSERT INTO search_fields(content,kind,namespace,name,element,text)
             VALUES (?1,?2,?3,?4,?5,?6)",
        )
        .map_err(db)?;
    let mut gram_statement = sql
        .prepare_cached("INSERT INTO search_field_grams(rowid,grams) VALUES (?1,?2)")
        .map_err(db)?;
    let mut inserted = 0i64;
    for projection in search::projection_values(content) {
        let harmion_node::search::ProjectionField {
            field,
            element,
            normalized,
        } = projection;
        let (kind, namespace, name) = match &field {
            SearchField::Body => (0i64, "", ""),
            SearchField::Attribute { namespace, key } => (1i64, namespace.as_str(), key.as_str()),
        };
        field_statement
            .execute(params![id, kind, namespace, name, element, normalized])
            .map_err(db)?;
        let row_id = sql.last_insert_rowid();
        let grams = grams_for_text(&normalized);
        gram_statement.execute(params![row_id, grams]).map_err(db)?;
        inserted += 1;
    }
    if inserted > 0 {
        sql.execute(
            "UPDATE search_index_meta SET field_rows=field_rows+?1 WHERE singleton=1",
            [inserted],
        )
        .map_err(db)?;
    }
    Ok(())
}

/// Removes derived search rows for one Content.
pub(super) fn remove_fields(sql: &Connection, content: ContentId) -> Result<(), Error> {
    let ids: Vec<i64> = {
        let mut statement = sql
            .prepare_cached("SELECT id FROM search_fields WHERE content=?1")
            .map_err(db)?;
        statement
            .query_map([content.0], |row| row.get(0))
            .map_err(db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db)?
    };
    if ids.is_empty() {
        return Ok(());
    }
    let mut delete = sql
        .prepare_cached("DELETE FROM search_field_grams WHERE rowid=?1")
        .map_err(db)?;
    for id in &ids {
        delete.execute([id]).map_err(db)?;
    }
    sql.execute("DELETE FROM search_fields WHERE content=?1", [content.0])
        .map_err(db)?;
    sql.execute(
        "UPDATE search_index_meta SET field_rows=MAX(0,field_rows-?1) WHERE singleton=1",
        [ids.len() as i64],
    )
    .map_err(db)?;
    Ok(())
}

const TOKEN_ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

fn encode_scalar(code: u32) -> [u8; 4] {
    let mut out = *b"0000";
    let mut value = code;
    for slot in out.iter_mut().rev() {
        *slot = TOKEN_ALPHABET[(value % 36) as usize];
        value /= 36;
    }
    out
}

fn append_token(out: &mut String, prefix: char, parts: &[char]) {
    out.push(prefix);
    for part in parts {
        let bytes = encode_scalar(*part as u32);
        for byte in bytes {
            out.push(byte as char);
        }
    }
}

fn append_encoded_scalar(out: &mut String, code: u32) {
    for byte in encode_scalar(code) {
        out.push(byte as char);
    }
}

fn grams_for_text(text: &str) -> String {
    let mut unigrams = BTreeSet::new();
    let mut bigrams = BTreeSet::new();
    let mut previous: Option<u32> = None;
    for c in text.chars() {
        let code = c as u32;
        unigrams.insert(code);
        if let Some(prev) = previous {
            bigrams.insert(((prev as u64) << 21) | code as u64);
        }
        previous = Some(code);
    }
    let mut out = String::with_capacity(unigrams.len() * 6 + bigrams.len() * 10);
    for code in unigrams {
        out.push('u');
        append_encoded_scalar(&mut out, code);
        out.push(' ');
    }
    for pair in bigrams {
        out.push('b');
        append_encoded_scalar(&mut out, (pair >> 21) as u32);
        append_encoded_scalar(&mut out, (pair & 0x1f_ffff) as u32);
        out.push(' ');
    }
    out
}

fn token_for(prefix: char, parts: &[char]) -> String {
    let mut token = String::with_capacity(5);
    append_token(&mut token, prefix, parts);
    token
}

fn fts_exact_query(term: &str) -> String {
    let chars: Vec<char> = term.chars().collect();
    if chars.len() == 1 {
        return format!("\"{}\"", token_for('u', &chars[..1]));
    }
    let mut bigrams = BTreeSet::new();
    for pair in chars.windows(2) {
        bigrams.insert(token_for('b', &[pair[0], pair[1]]));
    }
    match bigrams.len() {
        0 => "\"\"".to_owned(),
        1 => format!("\"{}\"", bigrams.iter().next().unwrap()),
        _ => format!(
            "({})",
            bigrams
                .iter()
                .map(|token| format!("\"{token}\""))
                .collect::<Vec<_>>()
                .join(" AND ")
        ),
    }
}

fn fts_typo_query(term: &str) -> Option<String> {
    let chars: Vec<char> = term.chars().collect();
    if max_edits(chars.len()) == 0 {
        return None;
    }
    match chars.len() {
        len if len == 3 || len == 4 || len == 7 => {
            let mut distinct = Vec::new();
            let mut seen = BTreeSet::new();
            for c in &chars {
                if seen.insert(*c as u32) {
                    distinct.push(*c);
                }
            }
            let keep = distinct
                .len()
                .saturating_sub(max_edits(len))
                .max(1)
                .min(distinct.len());
            let mut groups = Vec::new();
            let mut current = Vec::new();
            combinations(&distinct, keep, 0, &mut current, &mut groups);
            let expression = groups
                .iter()
                .map(|group| {
                    format!(
                        "({})",
                        group
                            .iter()
                            .map(|c| format!("\"{}\"", token_for('u', &[*c])))
                            .collect::<Vec<_>>()
                            .join(" AND ")
                    )
                })
                .collect::<Vec<_>>()
                .join(" OR ");
            Some(format!("({expression})"))
        }
        len => {
            let mut bigrams = BTreeSet::new();
            for pair in chars.windows(2) {
                bigrams.insert(token_for('b', &[pair[0], pair[1]]));
            }
            let bigrams: Vec<String> = bigrams.into_iter().collect();
            let limit = max_edits(len);
            let safe_shared = bigrams.len().saturating_sub(3 * limit).max(1);
            let mut choose = safe_shared.min(bigrams.len());
            while choose > 1 && combination_count(bigrams.len(), choose) > 128 {
                choose -= 1;
            }
            if choose <= 1 {
                let expression = bigrams
                    .iter()
                    .map(|token| format!("\"{token}\""))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                return Some(format!("({expression})"));
            }
            let mut groups = Vec::new();
            let mut current = Vec::new();
            combinations(&bigrams, choose, 0, &mut current, &mut groups);
            let expression = groups
                .iter()
                .map(|group| {
                    format!(
                        "({})",
                        group
                            .iter()
                            .map(|token| format!("\"{token}\""))
                            .collect::<Vec<_>>()
                            .join(" AND ")
                    )
                })
                .collect::<Vec<_>>()
                .join(" OR ");
            Some(format!("({expression})"))
        }
    }
}

fn combination_count(n: usize, k: usize) -> usize {
    if k == 0 || k > n {
        return 1;
    }
    let k = k.min(n - k);
    let mut result = 1usize;
    for i in 1..=k {
        result = result.saturating_mul(n - k + i) / i;
        if result > 128 {
            return result;
        }
    }
    result
}

fn combinations<T: Clone>(
    items: &[T],
    choose: usize,
    start: usize,
    current: &mut Vec<T>,
    output: &mut Vec<Vec<T>>,
) {
    if current.len() == choose {
        output.push(current.clone());
        return;
    }
    let needed = choose - current.len();
    if items.len() - start < needed {
        return;
    }
    for index in start..=items.len() - needed {
        current.push(items[index].clone());
        combinations(items, choose, index + 1, current, output);
        current.pop();
    }
}

struct Survivor {
    edited_at: i64,
    score: ContentScore,
}

type ContentMatches = BTreeMap<ContentId, (i64, Vec<(usize, u32, bool)>)>;

fn apply_matches(
    fields: &mut [(u32, u32)],
    occurrences: &mut u32,
    matches: Vec<(usize, u32, bool)>,
) {
    for (index, exact_occurrences, typo) in matches {
        if exact_occurrences > 0 {
            fields[index].0 += 1;
            *occurrences = occurrences.saturating_add(exact_occurrences);
        } else if typo {
            fields[index].1 += 1;
            *occurrences = occurrences.saturating_add(1);
        }
    }
}

fn candidate_sql(constraints: &str, field_filter: &str, survivor_count: usize) -> String {
    let survivor_clause = if survivor_count > 0 {
        format!(
            "AND sf.content IN ({})",
            vec!["?"; survivor_count].join(",")
        )
    } else {
        String::new()
    };
    format!(
        "SELECT sf.content, sf.kind, sf.namespace, sf.name, sf.text, sc.last_edited_at
         FROM search_field_grams
         JOIN search_fields sf ON sf.id = search_field_grams.rowid
         JOIN search_contents sc ON sc.content = sf.content
         WHERE sf.content IN (SELECT content FROM search_contents WHERE {constraints})
           AND {field_filter}
           {survivor_clause}
           AND search_field_grams MATCH ?"
    )
}

fn survivor_ids(survivors: Option<&BTreeMap<ContentId, Survivor>>) -> Vec<Vec<u8>> {
    match survivors {
        Some(current) if !current.is_empty() && current.len() <= 1024 => {
            current.keys().map(|content| content.0.to_vec()).collect()
        }
        _ => Vec::new(),
    }
}

/// Computes the complete ranked Content ID list from the derived index.
pub(super) fn ranked(
    sql: &Connection,
    query: &SearchQuery,
    app: AppId,
    read: &Filter,
) -> Result<Vec<ContentId>, Error> {
    if query.terms.is_empty() {
        return Ok(Vec::new());
    }
    let (constraints, constraint_bindings) =
        query::search_constraints(&query.condition, read, Some(app))?;
    let mut field_clauses = Vec::new();
    let mut field_bindings = Vec::new();
    for field in &query.fields {
        match field {
            SearchField::Body => field_clauses.push("sf.kind=0".to_owned()),
            SearchField::Attribute { namespace, key } => {
                field_clauses.push("(sf.kind=1 AND sf.namespace=? AND sf.name=?)".to_owned());
                field_bindings.push(Value::Text(namespace.clone()));
                field_bindings.push(Value::Text(key.clone()));
            }
        }
    }
    let field_filter = format!("({})", field_clauses.join(" OR "));
    let mut survivors: Option<BTreeMap<ContentId, Survivor>> = None;
    let mut work = 0u64;
    for term in &query.terms {
        if survivors.as_ref().is_some_and(|current| current.is_empty()) {
            break;
        }
        let term_chars_count = term.chars().count().max(1) as u64;
        let survivor_ids = survivor_ids(survivors.as_ref());
        let statement_sql = candidate_sql(&constraints, &field_filter, survivor_ids.len());
        let mut term_fields: BTreeMap<(ContentId, usize), (i64, u32, bool)> = BTreeMap::new();
        let mut exact_fields: HashSet<(ContentId, usize)> = HashSet::new();

        // Exact candidates require every distinct bigram of the term (or the
        // unigram for a one-character term), then count exact occurrences.
        {
            let mut bindings = constraint_bindings.clone();
            bindings.extend(field_bindings.iter().cloned());
            bindings.extend(survivor_ids.iter().map(|id| Value::Blob(id.clone())));
            bindings.push(Value::Text(fts_exact_query(term)));
            let mut statement = sql
                .prepare(&statement_sql)
                .map_err(|_| Error::SearchUnavailable)?;
            let mut rows = statement
                .query(params_from_iter(bindings.iter()))
                .map_err(|_| Error::SearchUnavailable)?;
            while let Some(row) = rows.next().map_err(|_| Error::SearchUnavailable)? {
                let content = ContentId(fixed(row.get(0).map_err(|_| Error::SearchUnavailable)?)?);
                let kind: i64 = row.get(1).map_err(|_| Error::SearchUnavailable)?;
                let namespace: String = row.get(2).map_err(|_| Error::SearchUnavailable)?;
                let name: String = row.get(3).map_err(|_| Error::SearchUnavailable)?;
                let edited_at: i64 = row.get(5).map_err(|_| Error::SearchUnavailable)?;
                if let Some(current) = survivors.as_ref()
                    && !current.contains_key(&content)
                {
                    continue;
                }
                let Some(index) = field_index(&query.fields, kind, &namespace, &name) else {
                    continue;
                };
                let text: String = row.get(4).map_err(|_| Error::SearchUnavailable)?;
                work = work.saturating_add(text.chars().count() as u64);
                if work > search::MAX_SEARCH_WORK {
                    return Err(Error::SearchTooBroad);
                }
                let occurrences = text.matches(term.as_str()).count();
                if occurrences > 0 {
                    exact_fields.insert((content, index));
                    let entry = term_fields
                        .entry((content, index))
                        .or_insert((edited_at, 0, false));
                    entry.0 = edited_at;
                    entry.1 = entry
                        .1
                        .saturating_add(occurrences.min(u32::MAX as usize) as u32);
                }
            }
        }

        // Typo candidates are only checked for fields that did not already have
        // an exact match. Fields known not to be survivors or exact matches are
        // skipped before their text is materialized.
        if let Some(typo_query) = fts_typo_query(term) {
            let mut bindings = constraint_bindings.clone();
            bindings.extend(field_bindings.iter().cloned());
            bindings.extend(survivor_ids.iter().map(|id| Value::Blob(id.clone())));
            bindings.push(Value::Text(typo_query));
            let mut statement = sql
                .prepare(&statement_sql)
                .map_err(|_| Error::SearchUnavailable)?;
            let mut rows = statement
                .query(params_from_iter(bindings.iter()))
                .map_err(|_| Error::SearchUnavailable)?;
            while let Some(row) = rows.next().map_err(|_| Error::SearchUnavailable)? {
                let content = ContentId(fixed(row.get(0).map_err(|_| Error::SearchUnavailable)?)?);
                let kind: i64 = row.get(1).map_err(|_| Error::SearchUnavailable)?;
                let namespace: String = row.get(2).map_err(|_| Error::SearchUnavailable)?;
                let name: String = row.get(3).map_err(|_| Error::SearchUnavailable)?;
                let edited_at: i64 = row.get(5).map_err(|_| Error::SearchUnavailable)?;
                if let Some(current) = survivors.as_ref()
                    && !current.contains_key(&content)
                {
                    continue;
                }
                let Some(index) = field_index(&query.fields, kind, &namespace, &name) else {
                    continue;
                };
                if exact_fields.contains(&(content, index)) {
                    continue;
                }
                let text: String = row.get(4).map_err(|_| Error::SearchUnavailable)?;
                let text_chars = text.chars().count() as u64;
                work = work.saturating_add(text_chars.saturating_mul(term_chars_count));
                if work > search::MAX_SEARCH_WORK {
                    return Err(Error::SearchTooBroad);
                }
                if search::typo_matches_value(term, &text) {
                    let entry = term_fields
                        .entry((content, index))
                        .or_insert((edited_at, 0, false));
                    entry.0 = edited_at;
                    entry.2 = true;
                }
            }
        }

        let mut matches_by_content: ContentMatches = BTreeMap::new();
        for ((content, index), (edited_at, exact_occurrences, typo)) in term_fields {
            let entry = matches_by_content
                .entry(content)
                .or_insert((edited_at, Vec::new()));
            entry.0 = edited_at;
            entry.1.push((index, exact_occurrences, typo));
        }
        match survivors.take() {
            None => {
                let mut next = BTreeMap::new();
                for (content, (edited_at, matches)) in matches_by_content {
                    let mut fields = vec![(0u32, 0u32); query.fields.len()];
                    let mut occurrences = 0u32;
                    apply_matches(&mut fields, &mut occurrences, matches);
                    next.insert(
                        content,
                        Survivor {
                            edited_at,
                            score: ContentScore {
                                fields,
                                occurrences,
                            },
                        },
                    );
                }
                survivors = Some(next);
            }
            Some(current) => {
                let mut next = BTreeMap::new();
                for (content, mut survivor) in current {
                    let Some((edited_at, matches)) = matches_by_content.remove(&content) else {
                        continue;
                    };
                    survivor.edited_at = edited_at;
                    apply_matches(
                        &mut survivor.score.fields,
                        &mut survivor.score.occurrences,
                        matches,
                    );
                    next.insert(content, survivor);
                }
                survivors = Some(next);
            }
        }
    }
    let mut scored: Vec<(ContentScore, i64, ContentId)> = survivors
        .unwrap_or_default()
        .into_iter()
        .map(|(content, survivor)| (survivor.score, survivor.edited_at, content))
        .collect();
    scored.sort_by(|a, b| rank_order(&a.0, a.1, a.2, &b.0, b.1, b.2));
    Ok(scored.into_iter().map(|(_, _, content)| content).collect())
}

fn field_index(fields: &[SearchField], kind: i64, namespace: &str, name: &str) -> Option<usize> {
    fields.iter().position(|field| match field {
        SearchField::Body => kind == 0,
        SearchField::Attribute { namespace: ns, key } => {
            kind == 1 && ns == namespace && key == name
        }
    })
}
