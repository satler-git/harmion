//! Reference semantics for evaluating a query predicate on one Content snapshot.

use crate::{
    Error,
    access::{Grants, authenticate},
    application::TokenFormat,
    application::{Host, TokenPurpose, mint_token, view},
    storage::{Store, Transaction, read_content_graph},
};
use harmion_domain::{AttributeValue, ContentId, ContentSnapshot, FieldState, Life, UpdateId};
use harmion_protocol::{
    AppId, EditToken, MAX_APP_RESPONSE_BYTES, ReadView,
    query::{
        AttributePredicate, Condition, MAX_QUERY_PAGE_ITEMS, OrderOperator, OrderedValue,
        QueryCursor,
    },
    read_view_size,
};
use std::cmp::Ordering;
use std::collections::BTreeSet;

pub const QUERY_TTL_MICROS: i64 = 5 * 60 * 1_000_000;
pub const MAX_ACTIVE_QUERIES: u32 = 64;
pub const MAX_QUERY_VERSION_REFS: u32 = 1_000_000;

pub struct QueryPosition {
    pub session: QueryCursor,
    pub app: AppId,
    pub after: Option<ContentId>,
    pub expires_at: i64,
}

pub struct QueryRevision {
    pub content: ContentId,
    pub basis: BTreeSet<UpdateId>,
}

pub struct QueryPage {
    pub items: Vec<ReadView>,
    pub next: Option<QueryCursor>,
}

pub fn start(
    store: &mut impl Store,
    host: &mut impl Host,
    credential: impl Into<crate::access::Actor>,
    condition: &Condition,
    limit: u32,
    edit_tokens: bool,
    format: TokenFormat,
) -> Result<QueryPage, Error> {
    validate_limit(limit)?;
    let credential = credential.into();
    store.transaction(|tx| {
        let now = host.now_micros();
        let app = authenticate(tx, credential, now)?.app;
        let read = app.grants.read.as_ref().ok_or(Error::Forbidden)?;
        let session = QueryCursor(host.random_bytes()?);
        let expires_at = now.saturating_add(QUERY_TTL_MICROS).min(app.expires_at);
        tx.freeze_query(session, app.id, condition, read, now, expires_at)?;
        let result = page(
            tx,
            host,
            &app.grants,
            QueryPosition {
                session,
                app: app.id,
                after: None,
                expires_at,
            },
            limit,
            edit_tokens,
            format,
        )?;
        if result.next.is_none() {
            tx.discard_query(session)?;
        }
        Ok(result)
    })
}

pub fn next(
    store: &mut impl Store,
    host: &mut impl Host,
    credential: impl Into<crate::access::Actor>,
    cursor: QueryCursor,
    limit: u32,
    edit_tokens: bool,
    format: TokenFormat,
) -> Result<QueryPage, Error> {
    validate_limit(limit)?;
    let credential = credential.into();
    store.transaction(|tx| {
        let now = host.now_micros();
        let app = authenticate(tx, credential, now)?.app;
        let position = tx
            .query_position(cursor)?
            .filter(|position| position.app == app.id && position.expires_at > now)
            .ok_or(Error::QueryExpired)?;
        if app.grants.read.is_none() {
            return Err(Error::Forbidden);
        }
        page(tx, host, &app.grants, position, limit, edit_tokens, format)
    })
}

fn validate_limit(limit: u32) -> Result<(), Error> {
    if (1..=MAX_QUERY_PAGE_ITEMS).contains(&limit) {
        Ok(())
    } else {
        Err(Error::InvalidRequest)
    }
}

pub(crate) fn page(
    tx: &mut dyn Transaction,
    host: &mut impl Host,
    grants: &Grants,
    position: QueryPosition,
    limit: u32,
    edit_tokens: bool,
    format: TokenFormat,
) -> Result<QueryPage, Error> {
    // Bound work per request even when a grant change hides every candidate.
    let revisions = tx.query_revisions(&position, limit + 1)?;
    let mut more = revisions.len() > limit as usize;
    let mut items = Vec::new();
    let mut after = position.after;
    // Reserve the envelope, next cursor, and commas between items.
    let mut remaining = MAX_APP_RESPONSE_BYTES - 256;
    for revision in revisions.into_iter().take(limit as usize) {
        let graph = read_content_graph(tx, revision.content)?;
        let current = graph.snapshot(revision.content).ok_or(Error::CorruptLog)?;
        if grants.can_read_snapshot(&current) {
            let frozen = graph.snapshot_at(revision.content, &revision.basis)?;
            if grants.can_read_snapshot(&frozen) {
                let token_len = if edit_tokens {
                    crate::edit_token::token_bytes(format, frozen.basis.len())
                } else {
                    0
                };
                let mut item = view(&frozen, EditToken(vec![0; token_len]), grants);
                let Some(size) = read_view_size(&item, remaining) else {
                    if items.is_empty() {
                        return Err(Error::QueryItemTooLarge);
                    }
                    more = true;
                    break;
                };
                remaining -= size;
                if edit_tokens {
                    item.edit_token = mint_token(tx, host, &frozen, TokenPurpose::Edit, format)?;
                }
                items.push(item);
            }
        }
        after = Some(revision.content);
    }
    let next = if more {
        let after = after.ok_or(Error::CorruptLog)?;
        Some(tx.put_query_cursor(position.session, after, QueryCursor(host.random_bytes()?))?)
    } else {
        None
    };
    Ok(QueryPage { items, next })
}

/// The caller obtains the snapshot and current grants in the same transaction.
/// Storage adapters execute collection queries and must match these semantics.
pub fn matches(snapshot: &ContentSnapshot, grants: &Grants, condition: &Condition) -> bool {
    grants.can_read_snapshot(snapshot) && evaluate(snapshot, condition)
}

fn evaluate(snapshot: &ContentSnapshot, condition: &Condition) -> bool {
    match condition {
        Condition::And(conditions) => conditions.iter().all(|c| evaluate(snapshot, c)),
        Condition::Or(conditions) => conditions.iter().any(|c| evaluate(snapshot, c)),
        Condition::Not(condition) => !evaluate(snapshot, condition),
        Condition::Kind(kind) => snapshot.content.kinds.contains(kind),
        Condition::LastEditedAt {
            operator,
            utc_micros,
        } => matches_order(*operator, snapshot.updated_at.cmp(utc_micros)),
        Condition::Attribute { key, predicate } => snapshot
            .content
            .attributes
            .get(key)
            .is_some_and(|value| evaluate_attribute(value, predicate)),
        Condition::Conflicted => conflicted(snapshot),
    }
}

/// Conflict state is internal, so a hidden kind conflict still matches.
fn conflicted(snapshot: &ContentSnapshot) -> bool {
    snapshot.life == Life::Conflict || snapshot.fields.values().any(FieldState::is_conflicted)
}

fn matches_order(operator: OrderOperator, order: Ordering) -> bool {
    match operator {
        OrderOperator::Less => order == Ordering::Less,
        OrderOperator::LessOrEqual => order != Ordering::Greater,
        OrderOperator::Greater => order == Ordering::Greater,
        OrderOperator::GreaterOrEqual => order != Ordering::Less,
    }
}

fn evaluate_attribute(value: &AttributeValue, predicate: &AttributePredicate) -> bool {
    match (value, predicate) {
        (_, AttributePredicate::Exists) => true,
        (_, AttributePredicate::Eq(expected)) => value == expected,
        (
            _,
            AttributePredicate::Compare {
                operator,
                value: expected,
            },
        ) => {
            let order = match (value, expected) {
                (AttributeValue::Number(value), OrderedValue::Number(expected)) => {
                    value.cmp(expected)
                }
                (AttributeValue::String(value), OrderedValue::String(expected)) => {
                    value.cmp(expected)
                }
                _ => return false,
            };
            matches_order(*operator, order)
        }
        (AttributeValue::Array(values), AttributePredicate::Contains(expected)) => {
            values.contains(expected)
        }
        (AttributeValue::Array(values), AttributePredicate::ContainsAny(expected)) => {
            expected.iter().any(|item| values.contains(item))
        }
        (AttributeValue::Array(values), AttributePredicate::ContainsAll(expected)) => {
            expected.iter().all(|item| values.contains(item))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_domain::{Candidate, Content, Field, Value};
    use std::cmp::Ordering;
    use std::collections::BTreeMap;

    fn snapshot(life: Life, conflicted_body: bool) -> ContentSnapshot {
        let mut fields = BTreeMap::new();
        if conflicted_body {
            fields.insert(
                Field::Body,
                FieldState {
                    selected: UpdateId([1; 32]),
                    candidates: vec![
                        Candidate {
                            value: Value::Body("left".into()),
                            versions: [UpdateId([1; 32])].into(),
                        },
                        Candidate {
                            value: Value::Body("right".into()),
                            versions: [UpdateId([2; 32])].into(),
                        },
                    ],
                },
            );
        }
        ContentSnapshot {
            content: Content {
                id: ContentId([1; 32]),
                body: String::new(),
                attributes: BTreeMap::new(),
                kinds: Default::default(),
            },
            life,
            created_at: 0,
            updated_at: 0,
            basis: Default::default(),
            fields,
        }
    }

    #[test]
    fn query_ttl_is_five_minutes_in_microseconds() {
        assert_eq!(QUERY_TTL_MICROS, 300_000_000);
    }

    #[test]
    fn query_limits_reject_zero_and_anything_above_the_page_cap() {
        assert!(validate_limit(1).is_ok());
        assert!(validate_limit(MAX_QUERY_PAGE_ITEMS).is_ok());
        assert!(matches!(validate_limit(0), Err(Error::InvalidRequest)));
        assert!(matches!(
            validate_limit(MAX_QUERY_PAGE_ITEMS + 1),
            Err(Error::InvalidRequest)
        ));
    }

    #[test]
    fn ordering_operators_only_include_equality_for_or_equal_operators() {
        assert!(!matches_order(OrderOperator::Less, Ordering::Equal));
        assert!(matches_order(OrderOperator::LessOrEqual, Ordering::Equal));
        assert!(!matches_order(OrderOperator::Greater, Ordering::Equal));
        assert!(matches_order(
            OrderOperator::GreaterOrEqual,
            Ordering::Equal
        ));
        assert!(matches_order(OrderOperator::Less, Ordering::Less));
        assert!(matches_order(OrderOperator::LessOrEqual, Ordering::Less));
        assert!(matches_order(OrderOperator::Greater, Ordering::Greater));
        assert!(matches_order(
            OrderOperator::GreaterOrEqual,
            Ordering::Greater
        ));
        assert!(!matches_order(
            OrderOperator::LessOrEqual,
            Ordering::Greater
        ));
        assert!(!matches_order(
            OrderOperator::GreaterOrEqual,
            Ordering::Less
        ));
    }

    #[test]
    fn conflict_state_covers_deletion_and_publicly_hidden_field_conflicts() {
        assert!(!conflicted(&snapshot(Life::Live, false)));
        assert!(!conflicted(&snapshot(Life::Deleted, false)));
        assert!(conflicted(&snapshot(Life::Conflict, false)));
        assert!(conflicted(&snapshot(Life::Live, true)));
    }
}
