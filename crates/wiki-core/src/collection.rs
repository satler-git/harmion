/// The collection subset of the Folio Query syntax. Terms are joined by AND.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionTerm {
    Kind(String),
    StringEquals {
        namespace: String,
        key: String,
        value: String,
    },
}

/// The maximum number of collection items rendered for one query block. The
/// query keeps every match in memory, but drawing/loading is bounded.
pub const COLLECTION_MAX_ITEMS: usize = 100;

/// Why a `!{{ query }}` body is not a supported collection query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionQueryError {
    Empty,
    MissingEquals { term: String },
    EmptyValue { field: String },
    InvalidKind { value: String },
    InvalidAttribute { field: String },
    Placeholder,
    ControlCharacter,
}

impl std::fmt::Display for CollectionQueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "the query is empty"),
            Self::MissingEquals { term } => write!(f, "term {term:?} needs '='"),
            Self::EmptyValue { field } => write!(f, "the value of {field:?} is empty"),
            Self::InvalidKind { value } => write!(f, "invalid kind {value:?}"),
            Self::InvalidAttribute { field } => {
                write!(f, "invalid attribute {field:?}; expected namespace.key")
            }
            Self::Placeholder => {
                write!(
                    f,
                    "a template placeholder was not expanded; generate the page first"
                )
            }
            Self::ControlCharacter => write!(f, "the query contains a control character"),
        }
    }
}

impl std::error::Error for CollectionQueryError {}

fn identifier(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Parse the supported collection query and explain a rejection. The subset is
/// `kind=<kind>` and `<namespace>.<key>=<exact string>`, joined by commas.
pub fn parse_collection_query_detailed(
    text: &str,
) -> Result<Vec<CollectionTerm>, CollectionQueryError> {
    if text.trim().is_empty() {
        return Err(CollectionQueryError::Empty);
    }
    let mut terms = Vec::new();
    for raw in text.split(',') {
        let term = raw.trim();
        if term.is_empty() {
            return Err(CollectionQueryError::MissingEquals {
                term: raw.to_owned(),
            });
        }
        let Some((field, value)) = term.split_once('=') else {
            return Err(CollectionQueryError::MissingEquals {
                term: term.to_owned(),
            });
        };
        let field = field.trim();
        let value = value.trim();
        if field.is_empty() {
            return Err(CollectionQueryError::InvalidAttribute {
                field: field.to_owned(),
            });
        }
        if value.is_empty() {
            return Err(CollectionQueryError::EmptyValue {
                field: field.to_owned(),
            });
        }
        if value.contains('{') || value.contains('}') {
            return Err(CollectionQueryError::Placeholder);
        }
        if value.chars().any(char::is_control) {
            return Err(CollectionQueryError::ControlCharacter);
        }
        if field == "kind" {
            if !identifier(value) {
                return Err(CollectionQueryError::InvalidKind {
                    value: value.to_owned(),
                });
            }
            terms.push(CollectionTerm::Kind(value.to_owned()));
            continue;
        }
        let Some((namespace, key)) = field.split_once('.') else {
            return Err(CollectionQueryError::InvalidAttribute {
                field: field.to_owned(),
            });
        };
        if !identifier(namespace) || !identifier(key) {
            return Err(CollectionQueryError::InvalidAttribute {
                field: field.to_owned(),
            });
        }
        terms.push(CollectionTerm::StringEquals {
            namespace: namespace.to_owned(),
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }
    Ok(terms)
}

pub fn parse_collection_query(text: &str) -> Option<Vec<CollectionTerm>> {
    parse_collection_query_detailed(text).ok()
}

/// One Content as seen by collection evaluation. Metadata comes from the
/// subscribed summary; no body or extra RPC is needed.
pub trait CollectionCandidate {
    fn content_id(&self) -> &str;
    fn has_kind(&self, kind: &str) -> bool;
    /// Whether the attribute equals `value`. Candidates may treat a list
    /// attribute (for example `wiki.tags`) as a membership match.
    fn attribute_matches(&self, namespace: &str, key: &str, value: &str) -> bool;
}

/// Whether one candidate satisfies every term (implicit AND).
pub fn collection_matches<C: CollectionCandidate + ?Sized>(
    terms: &[CollectionTerm],
    candidate: &C,
) -> bool {
    terms.iter().all(|term| match term {
        CollectionTerm::Kind(kind) => candidate.has_kind(kind),
        CollectionTerm::StringEquals {
            namespace,
            key,
            value,
        } => candidate.attribute_matches(namespace, key, value),
    })
}

/// Expand matches in deterministic Content ID order without reopening
/// ancestors. Kept for callers that already hold the matched IDs.
pub fn collection_members(mut ids: Vec<String>, ancestors: &[String]) -> Vec<String> {
    ids.retain(|id| !ancestors.contains(id));
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Expand and sort IDs, then apply the display limit. Returns the shown IDs
/// and how many matches were hidden by the limit.
pub fn collection_members_limited(
    ids: Vec<String>,
    ancestors: &[String],
    limit: usize,
) -> (Vec<String>, usize) {
    let mut members = collection_members(ids, ancestors);
    let total = members.len();
    members.truncate(limit);
    let hidden = total.saturating_sub(members.len());
    (members, hidden)
}

/// Select candidates matching `terms` in sorted Content ID order, excluding
/// ancestors/self, and return the shown items with the hidden count.
pub fn select_collection<'a, C: CollectionCandidate + ?Sized>(
    terms: &[CollectionTerm],
    items: &[&'a C],
    ancestors: &[String],
    limit: usize,
) -> (Vec<&'a C>, usize) {
    let mut selected: Vec<&'a C> = items
        .iter()
        .copied()
        .filter(|item| collection_matches(terms, *item))
        .collect();
    selected.sort_by(|left, right| left.content_id().cmp(right.content_id()));
    selected.dedup_by(|left, right| left.content_id() == right.content_id());
    selected.retain(|item| !ancestors.iter().any(|id| id == item.content_id()));
    let total = selected.len();
    selected.truncate(limit);
    let hidden = total.saturating_sub(selected.len());
    (selected, hidden)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Item {
        id: String,
        kinds: Vec<String>,
        attributes: Vec<(String, String, String)>,
    }

    impl Item {
        fn new(id: &str, kinds: &[&str], attributes: &[(&str, &str, &str)]) -> Self {
            Self {
                id: id.to_owned(),
                kinds: kinds.iter().map(|kind| (*kind).to_owned()).collect(),
                attributes: attributes
                    .iter()
                    .map(|(namespace, key, value)| {
                        (
                            (*namespace).to_owned(),
                            (*key).to_owned(),
                            (*value).to_owned(),
                        )
                    })
                    .collect(),
            }
        }
    }

    impl CollectionCandidate for Item {
        fn content_id(&self) -> &str {
            &self.id
        }

        fn has_kind(&self, kind: &str) -> bool {
            self.kinds.iter().any(|candidate| candidate == kind)
        }

        fn attribute_matches(&self, namespace: &str, key: &str, value: &str) -> bool {
            self.attributes
                .iter()
                .any(|(ns, k, v)| ns == namespace && k == key && v == value)
        }
    }

    #[test]
    fn reads_existing_query_terms_as_kind_and_exact_strings() {
        assert_eq!(
            parse_collection_query(
                "kind=wiki, wiki.daily-ext-date = 2026-12-03, user.status=読書中"
            ),
            Some(vec![
                CollectionTerm::Kind("wiki".into()),
                CollectionTerm::StringEquals {
                    namespace: "wiki".into(),
                    key: "daily-ext-date".into(),
                    value: "2026-12-03".into(),
                },
                CollectionTerm::StringEquals {
                    namespace: "user".into(),
                    key: "status".into(),
                    value: "読書中".into(),
                },
            ]),
        );
        assert_eq!(
            parse_collection_query("kind=wiki, wiki.daily-ext-date = {today}"),
            None
        );
        assert_eq!(parse_collection_query("kind=wiki, user.score > 5"), None);
        assert_eq!(
            parse_collection_query("kind=wiki, user.status != 読書中"),
            None
        );
    }

    #[test]
    fn syntax_errors_are_distinguished() {
        assert_eq!(
            parse_collection_query_detailed("  "),
            Err(CollectionQueryError::Empty)
        );
        assert_eq!(
            parse_collection_query_detailed("kind=wiki, user.status"),
            Err(CollectionQueryError::MissingEquals {
                term: "user.status".into()
            })
        );
        assert_eq!(
            parse_collection_query_detailed("kind=wiki,"),
            Err(CollectionQueryError::MissingEquals { term: "".into() })
        );
        assert_eq!(
            parse_collection_query_detailed("kind=wiki, user.status="),
            Err(CollectionQueryError::EmptyValue {
                field: "user.status".into()
            })
        );
        assert_eq!(
            parse_collection_query_detailed("kind=wiki, status=active"),
            Err(CollectionQueryError::InvalidAttribute {
                field: "status".into()
            })
        );
        assert_eq!(
            parse_collection_query_detailed("kind=bad kind"),
            Err(CollectionQueryError::InvalidKind {
                value: "bad kind".into()
            })
        );
        assert_eq!(
            parse_collection_query_detailed("kind=wiki, wiki.date={today}"),
            Err(CollectionQueryError::Placeholder)
        );
        assert_eq!(
            parse_collection_query_detailed("kind=wiki, user.x=a\nb"),
            Err(CollectionQueryError::ControlCharacter)
        );
    }

    #[test]
    fn orders_matches_and_omits_ancestors() {
        assert_eq!(
            collection_members(vec!["c".into(), "b".into(), "a".into()], &["b".into()]),
            ["a", "c"]
        );
        assert_eq!(
            collection_members_limited(
                vec!["d".into(), "b".into(), "c".into(), "a".into()],
                &["b".into()],
                2
            ),
            (vec!["a".into(), "c".into()], 1)
        );
    }

    #[test]
    fn evaluates_kind_and_attribute_terms_in_id_order() {
        let b = Item::new("b", &["wiki"], &[("wiki", "daily-ext-date", "2026-12-03")]);
        let a = Item::new("a", &["wiki"], &[("wiki", "daily-ext-date", "2026-12-03")]);
        let c = Item::new("c", &["wiki"], &[("wiki", "daily-ext-date", "2026-12-02")]);
        let other = Item::new("d", &["mote"], &[("wiki", "daily-ext-date", "2026-12-03")]);
        let items = [b.clone(), c, a.clone(), other];
        let refs: Vec<&Item> = items.iter().collect();
        let terms = parse_collection_query("kind=wiki, wiki.daily-ext-date=2026-12-03")
            .expect("supported query");
        let (selected, hidden) = select_collection(&terms, &refs, &[], COLLECTION_MAX_ITEMS);
        assert_eq!(
            selected
                .iter()
                .map(|item| item.content_id())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(hidden, 0);
        // An ancestor/self match is removed after sorting, not returned as a hole.
        let (selected, hidden) =
            select_collection(&terms, &refs, &["a".into()], COLLECTION_MAX_ITEMS);
        assert_eq!(
            selected
                .iter()
                .map(|item| item.content_id())
                .collect::<Vec<_>>(),
            ["b"]
        );
        assert_eq!(hidden, 0);
        // The limit reports how many matches were hidden.
        let (selected, hidden) = select_collection(&terms, &refs, &[], 1);
        assert_eq!(selected.len(), 1);
        assert_eq!(hidden, 1);
    }

    #[test]
    fn daily_template_supplies_a_literal_before_document_parsing() {
        let source = "!{{ kind=wiki, wiki.daily-ext-date = {today} }}";
        let generated = crate::render_template(source, "2026-12-03", "2026-12-03", "2026-12-02");
        let document = crate::parse_document(&generated).unwrap();
        let crate::BlockKind::Embed(crate::Embed::Query {
            terms: Some(terms), ..
        }) = &document.blocks[0].kind
        else {
            panic!("expected a typed collection")
        };
        assert!(matches!(
            &terms[1],
            CollectionTerm::StringEquals { value, .. } if value == "2026-12-03"
        ));
    }
}
