use super::*;
use harmion_domain::{AttributeKey, Content, ContentId};
use std::collections::{BTreeMap, BTreeSet};

fn attr(key: &str, value: AttributeValue) -> (AttributeKey, AttributeValue) {
    (
        AttributeKey {
            namespace: "wiki".into(),
            key: key.into(),
        },
        value,
    )
}

#[test]
fn exact_terms_are_split_deduplicated_and_and_combined() {
    let query = parse_query(
        " 同期　ｓｅａｒｃｈ 同期 ",
        None,
        &Condition::And(Vec::new()),
    )
    .unwrap();
    assert_eq!(query.terms, vec!["同期", "search"]);
    assert_eq!(query.fields, vec![SearchField::Body]);
    assert!(parse_query("   ", None, &Condition::And(Vec::new())).is_err());
    assert!(parse_query("x", Some(&[]), &Condition::And(Vec::new())).is_err());
}

#[test]
fn typo_bounds_and_no_reading_substitution() {
    assert!(typo_matches(
        &"search".chars().collect::<Vec<_>>(),
        &"serach".chars().collect::<Vec<_>>(),
        1
    ));
    // Two characters never get typo tolerance, so 同機 does not match 同期.
    assert_eq!(max_edits(2), 0);
    assert_eq!(max_edits(3), 1);
    assert_eq!(max_edits(6), 1);
    assert_eq!(max_edits(7), 2);
    assert!(!typo_matches(
        &"abc".chars().collect::<Vec<_>>(),
        &"axc".chars().collect::<Vec<_>>(),
        0
    ));
    assert!(typo_matches(
        &"abc".chars().collect::<Vec<_>>(),
        &"acb".chars().collect::<Vec<_>>(),
        1
    ));
}

#[test]
fn typo_handles_each_single_edit_and_two_edits_only_for_long_terms() {
    let matches = |term: &str, value: &str| {
        let term: Vec<char> = term.chars().collect();
        let value: Vec<char> = value.chars().collect();
        typo_matches(&term, &value, max_edits(term.len()))
    };
    assert!(matches("search", "serch")); // deletion
    assert!(matches("search", "searcxh")); // insertion
    assert!(matches("search", "seorch")); // substitution
    assert!(matches("search", "serach")); // adjacent transposition
    assert!(!matches("同期", "同機")); // 2 characters have no typo match
    assert!(matches("abcdefg", "abxdeyg")); // 7 characters allow 2 edits
    assert!(!matches("abcdef", "abxdey")); // 6 characters allow only 1 edit
    assert!(!matches("abcdefg", "abxdeyz")); // 3 edits are too many
}

#[test]
fn ranking_prefers_earlier_fields_and_exact_terms() {
    let title = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let fields = vec![title, SearchField::Body];
    let title_hit = score_content(
        &["alpha".into()],
        &fields,
        &[vec!["alpha".into()], vec!["body".into()]],
    )
    .unwrap();
    let body_hit = score_content(
        &["alpha".into()],
        &fields,
        &[vec!["title".into()], vec!["alpha".into()]],
    )
    .unwrap();
    let id = ContentId([1; 32]);
    assert_eq!(
        rank_order(&title_hit, 0, id, &body_hit, 0, id),
        Ordering::Less
    );
    let exact = score_content(
        &["alpha".into()],
        &[SearchField::Body],
        &[vec!["alpha alpha".into()]],
    )
    .unwrap();
    let typo = score_content(
        &["alpha".into()],
        &[SearchField::Body],
        &[vec!["alpa".into()]],
    )
    .unwrap();
    assert_eq!(rank_order(&exact, 0, id, &typo, 0, id), Ordering::Less);
}

#[test]
fn excerpt_uses_nfkc_and_bounds_length() {
    let content = Content {
        id: ContentId([2; 32]),
        body: format!("{}ＡＢＣ hello {}", "あ".repeat(80), "x".repeat(200)),
        attributes: BTreeMap::from([
            attr("title", AttributeValue::String("Alpha Page".into())),
            attr(
                "aliases",
                AttributeValue::Array(vec![
                    AttributeValue::String("first".into()),
                    AttributeValue::String("second".into()),
                ]),
            ),
        ]),
        kinds: BTreeSet::new(),
    };
    let terms = vec!["abc".into()];
    let fields = vec![
        SearchField::Attribute {
            namespace: "wiki".into(),
            key: "title".into(),
        },
        SearchField::Body,
        SearchField::Attribute {
            namespace: "wiki".into(),
            key: "aliases".into(),
        },
    ];
    let item = content_item(&content, &terms, &fields);
    assert!(!item.fields[0].matched);
    assert_eq!(item.fields[0].excerpt.as_deref(), Some("Alpha Page"));
    assert!(item.fields[1].matched);
    let body = item.fields[1].excerpt.as_deref().unwrap();
    assert!(body.contains("ＡＢＣ"));
    assert!(body.chars().count() <= EXCERPT_LENGTH + 2);
    assert!(!item.fields[2].matched);
    assert_eq!(item.fields[2].excerpt.as_deref(), Some("first"));
}

#[test]
fn unicode_casefold_matches_case_insensitive_forms() {
    assert_eq!(normalize("Maße"), normalize("MASSE"));
    assert_eq!(normalize("Straße"), normalize("STRASSE"));
    assert_eq!(normalize("ΟΣ"), normalize("οσ"));
    assert_eq!(normalize("ＡＢＣ"), "abc");
    assert!(classify_match("masse", &normalize("Maße")).is_some());
    assert!(classify_match("οσ", &normalize("ΟΣ")).is_some());
}

#[test]
fn query_validation_deduplicates_fields_and_rejects_bad_attributes() {
    let condition = Condition::And(Vec::new());
    let duplicates = vec![SearchField::Body; MAX_SEARCH_FIELDS + 1];
    let query = parse_query("x", Some(&duplicates), &condition).unwrap();
    assert_eq!(query.fields, vec![SearchField::Body]);
    let mut unique = Vec::new();
    for index in 0..=MAX_SEARCH_FIELDS {
        unique.push(SearchField::Attribute {
            namespace: "wiki".into(),
            key: format!("k{index}"),
        });
    }
    assert!(parse_query("x", Some(&unique), &condition).is_err());
    assert!(
        parse_query(
            "x",
            Some(&[SearchField::Attribute {
                namespace: String::new(),
                key: "title".into(),
            }]),
            &condition
        )
        .is_err()
    );
    assert!(
        parse_query(
            "x",
            Some(&[SearchField::Attribute {
                namespace: "wiki".into(),
                key: String::new(),
            }]),
            &condition
        )
        .is_err()
    );
}

#[test]
fn long_matches_still_fit_the_excerpt_budget() {
    let body = "a".repeat(300);
    let content = Content {
        id: ContentId([9; 32]),
        body: body.clone(),
        attributes: BTreeMap::new(),
        kinds: BTreeSet::new(),
    };
    let item = content_item(&content, &[body], &[SearchField::Body]);
    let excerpt = item.fields[0].excerpt.as_deref().unwrap();
    assert!(excerpt.chars().count() <= EXCERPT_LENGTH + 2);
    assert!(excerpt.chars().count() < 300);
}

#[test]
fn input_bounds_and_syntax_are_literal() {
    let condition = Condition::And(Vec::new());
    assert!(parse_query(&"a".repeat(1024), None, &condition).is_ok());
    assert!(parse_query(&"a".repeat(1025), None, &condition).is_err());
    assert!(parse_query(&vec!["x"; 16].join(" "), None, &condition).is_ok());
    assert!(
        parse_query(
            &(0..17)
                .map(|i| format!("x{i}"))
                .collect::<Vec<_>>()
                .join(" "),
            None,
            &condition
        )
        .is_err()
    );
    assert!(validate_limit(1).is_ok());
    assert!(validate_limit(32).is_ok());
    assert!(validate_limit(0).is_err());
    assert!(validate_limit(33).is_err());
    let query = parse_query("\"alpha\" OR beta NOT gamma", None, &condition).unwrap();
    assert_eq!(query.terms, vec!["\"alpha\"", "or", "beta", "not", "gamma"]);
}

#[test]
fn terms_may_match_different_fields_and_non_string_values_are_ignored() {
    let title = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let body = SearchField::Body;
    let fields = vec![title, body];
    let values = vec![vec!["alpha".into()], vec!["beta".into()]];
    let score = score_content(&["alpha".into(), "beta".into()], &fields, &values).unwrap();
    assert_eq!(score.fields, vec![(1, 0), (1, 0)]);
    let content = Content {
        id: ContentId([4; 32]),
        body: String::new(),
        attributes: [
            attr("number", AttributeValue::Number("1".parse().unwrap())),
            attr(
                "array",
                AttributeValue::Array(vec![
                    AttributeValue::Number("1".parse().unwrap()),
                    AttributeValue::String("text".into()),
                ]),
            ),
            attr("empty", AttributeValue::String(String::new())),
        ]
        .into(),
        kinds: BTreeSet::new(),
    };
    let projections = projection_values(&content);
    assert_eq!(
        projections
            .iter()
            .map(|projection| projection.field.clone())
            .collect::<Vec<_>>(),
        vec![SearchField::Attribute {
            namespace: "wiki".into(),
            key: "array".into()
        }]
    );
    let item = content_item(
        &content,
        &["text".into()],
        &[
            SearchField::Body,
            SearchField::Attribute {
                namespace: "wiki".into(),
                key: "number".into(),
            },
            SearchField::Attribute {
                namespace: "wiki".into(),
                key: "empty".into(),
            },
        ],
    );
    assert_eq!(item.fields[0].excerpt.as_deref(), Some(""));
    assert!(item.fields[1].excerpt.is_none());
    assert_eq!(item.fields[2].excerpt.as_deref(), Some(""));
}

#[test]
fn osa_example_from_contract_does_not_match() {
    let term: Vec<char> = "abcdefg".chars().collect();
    let value: Vec<char> = "abcexdfg".chars().collect();
    assert!(!typo_matches(&term, &value, 2));
}

#[test]
fn search_capacity_is_per_app_for_sessions_and_result_slots() {
    let first = AppId([1; 32]);
    let second = AppId([2; 32]);
    let session = |app: AppId, results: usize| Session {
        app,
        expires_at: i64::MAX,
        terms: Vec::new(),
        fields: Vec::new(),
        results: vec![ContentId([0; 32]); results],
        cursors: BTreeMap::new(),
    };
    // Result slots are per App: one App at MAX_SEARCH_RESULTS does not block
    // another App.
    let mut state = State::default();
    state
        .sessions
        .insert([1; 32], session(first, MAX_SEARCH_RESULTS as usize));
    assert!(has_capacity(&state, first, 0));
    assert!(!has_capacity(&state, first, 1));
    assert!(has_capacity(&state, second, MAX_SEARCH_RESULTS as usize));
    assert!(!has_capacity(
        &state,
        second,
        MAX_SEARCH_RESULTS as usize + 1
    ));
    // Session count is per App too.
    let mut state = State::default();
    for i in 0..MAX_ACTIVE_SEARCHES {
        state.sessions.insert([i as u8; 32], session(first, 0));
    }
    assert!(!has_capacity(&state, first, 0));
    assert!(has_capacity(&state, second, 0));
}
