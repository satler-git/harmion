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

pub fn parse_collection_query(text: &str) -> Option<Vec<CollectionTerm>> {
    text.split(',')
        .map(|term| {
            let (field, value) = term.split_once('=')?;
            let field = field.trim();
            let value = value.trim();
            if value.is_empty() || value.starts_with('{') || value.chars().any(char::is_control) {
                return None;
            }
            if field == "kind" {
                return identifier(value).then(|| CollectionTerm::Kind(value.to_owned()));
            }
            let (namespace, key) = field.split_once('.')?;
            (identifier(namespace) && identifier(key)).then(|| CollectionTerm::StringEquals {
                namespace: namespace.to_owned(),
                key: key.to_owned(),
                value: value.to_owned(),
            })
        })
        .collect()
}

fn identifier(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Expand matches in deterministic Content ID order without reopening ancestors.
pub fn collection_members(mut ids: Vec<String>, ancestors: &[String]) -> Vec<String> {
    ids.retain(|id| !ancestors.contains(id));
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn orders_matches_and_omits_ancestors() {
        assert_eq!(
            collection_members(vec!["c".into(), "b".into(), "a".into()], &["b".into()]),
            ["a", "c"]
        );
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
