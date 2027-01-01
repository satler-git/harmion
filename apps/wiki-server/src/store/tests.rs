use super::*;
use crate::backend::NodeSavedOperation;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use std::path::Path;

fn sample_state() -> State {
    let mut page = Content::fixture(
        "p-test",
        "page",
        "Test page",
        "# Test\n\nbefore\n\n!```ledger\n2026-11-16 * x\n```\n\nafter\n".to_owned(),
    );
    page.updated_at = 1;
    State::from_contents([(page.id.clone(), page)].into_iter().collect())
}

#[test]
fn save_normalizes_the_body_to_one_final_newline() {
    let mut state = sample_state();
    let page = state.open("p-test").unwrap();
    let saved = state
        .save("p-test", page.rev, "no newline".to_owned())
        .unwrap();
    assert_eq!(saved.body, "no newline\n");
    let empty = state.save("p-test", saved.rev, String::new()).unwrap();
    assert_eq!(empty.body, "\n");
}

#[test]
fn updates_title_and_tags() {
    let mut state = sample_state();
    let page = state.open("p-test").unwrap();
    let updated = state
        .update_meta(
            "p-test",
            None,
            Some("Renamed".to_owned()),
            Some(vec!["a".to_owned(), "a".to_owned(), "b".to_owned()]),
            None,
        )
        .unwrap();
    assert_eq!(updated.title, "Renamed");
    assert_eq!(updated.tags, ["a", "b"]);
    assert_eq!(updated.rev, page.rev + 1);
    assert_eq!(state.open("p-test").unwrap().title, "Renamed");

    let error = state
        .update_meta("p-test", Some(99), Some("Nope".to_owned()), None, None)
        .unwrap_err();
    assert_eq!(error.code, 409);
}

#[test]
fn update_meta_replaces_attributes_wholesale_and_keeps_title() {
    let mut state = sample_state();
    let page = state.open("p-test").unwrap();
    let updated = state
        .update_meta_with_attributes(
            "p-test",
            Some(page.rev),
            None,
            None,
            None,
            Some(vec![
                Attribute::new("user", "status", json!("進行中")),
                Attribute::new("user", "due", json!({"date": "2026-12-31"})),
            ]),
        )
        .unwrap();
    assert_eq!(updated.title, page.title);
    assert_eq!(updated.rev, page.rev + 1);
    assert_eq!(updated.attributes.len(), 2);
    assert_eq!(updated.attributes[0].namespace, "user");
    assert_eq!(updated.attributes[0].key, "status");
    assert_eq!(updated.attributes[1].value, json!({"date": "2026-12-31"}));

    let replaced = state
        .update_meta_with_attributes(
            "p-test",
            None,
            None,
            None,
            None,
            Some(vec![Attribute::new("user", "status", json!("完了"))]),
        )
        .unwrap();
    assert_eq!(replaced.title, page.title);
    assert_eq!(replaced.rev, updated.rev + 1);
    assert_eq!(
        replaced.attributes,
        vec![Attribute::new("user", "status", json!("完了"))]
    );
    assert_eq!(
        state.open("p-test").unwrap().attributes,
        replaced.attributes
    );
}

#[test]
fn updating_backlink_pages_after_a_rename_keeps_the_source_basis_current() {
    let page = Content::fixture("p-source", "page", "Old", "body\n".to_owned());
    let backlink = Content::fixture("p-backlink", "page", "Other", "see [[Old]]\n".to_owned());
    let mut state = State::from_contents(
        [(page.id.clone(), page), (backlink.id.clone(), backlink)]
            .into_iter()
            .collect(),
    );

    let before = state.open("p-source").unwrap();
    let renamed = state
        .update_meta(
            "p-source",
            Some(before.rev),
            Some("New".to_owned()),
            None,
            None,
        )
        .unwrap();
    assert_eq!(renamed.rev, before.rev + 1);
    assert!(
        state
            .workspace("p-source")
            .unwrap()
            .links
            .backlinks
            .is_empty(),
        "the unrewritten reference no longer resolves to the renamed page"
    );

    let target = state.open("p-backlink").unwrap();
    state
        .save("p-backlink", target.rev, "see [[New]]\n".to_owned())
        .unwrap();
    let workspace = state.workspace("p-source").unwrap();
    assert!(
        workspace
            .links
            .backlinks
            .iter()
            .any(|summary| summary.id == "p-backlink"),
        "the rewritten backlink resolves to the renamed page again"
    );
    assert_eq!(
        workspace.page.rev, renamed.rev,
        "updating another page's body does not bump the renamed page's revision"
    );
    assert_eq!(
        workspace.page.edit_token, renamed.edit_token,
        "the renamed page's edit token is unchanged by the backlink save"
    );
    assert_eq!(workspace.page.update_id, renamed.update_id);

    let renamed_again = state
        .update_meta(
            "p-source",
            Some(workspace.page.rev),
            Some("Newer".to_owned()),
            None,
            None,
        )
        .unwrap();
    assert_eq!(renamed_again.title, "Newer");
    assert_eq!(renamed_again.rev, renamed.rev + 1);
}

#[test]
fn update_meta_attributes_obeys_revision_conflict() {
    let mut state = sample_state();
    let page = state.open("p-test").unwrap();
    let error = state
        .update_meta_with_attributes(
            "p-test",
            Some(page.rev.saturating_sub(1)),
            None,
            None,
            None,
            Some(vec![Attribute::new("user", "status", json!("blocked"))]),
        )
        .unwrap_err();
    assert_eq!(error.code, 409);
    let conflict = state.conflicts("p-test").unwrap();
    let fields = conflict["fields"].as_array().unwrap();
    let attribute_field = fields
        .iter()
        .find(|field| field["field"]["type"] == "attributes")
        .expect("attributes conflict field");
    assert_eq!(attribute_field["provided"][0]["key"], "status");
    assert_eq!(attribute_field["current"], json!([]));
    assert!(state.open("p-test").unwrap().attributes.is_empty());
}

#[test]
fn update_meta_attributes_preserves_existing_metadata() {
    let mut state = sample_state();
    let page = state.open("p-test").unwrap();
    let titled = state
        .update_meta(
            "p-test",
            Some(page.rev),
            Some("Renamed".to_owned()),
            Some(vec!["tag".to_owned()]),
            Some(vec!["alias".to_owned()]),
        )
        .unwrap();
    let updated = state
        .update_meta_with_attributes(
            "p-test",
            Some(titled.rev),
            None,
            None,
            None,
            Some(vec![Attribute::new("user", "status", json!("進行中"))]),
        )
        .unwrap();
    assert_eq!(updated.title, "Renamed");
    assert_eq!(updated.tags, ["tag"]);
    assert_eq!(updated.aliases, ["alias"]);
    assert_eq!(
        updated.attributes,
        vec![Attribute::new("user", "status", json!("進行中"))]
    );
}

#[test]
fn auto_convert_saves_page_and_snippets() {
    let mut state = sample_state();
    let page = state.open("p-test").unwrap();
    let report = state
        .save_with_conversion(
            "p-test",
            page.rev,
            "# Test\n\nbefore\n\n!```rust|code\nfn main() {}\n```\n\nafter\n".to_owned(),
        )
        .unwrap();
    assert_eq!(report.converted.len(), 1);
    assert!(report.failed.is_empty());
    assert!(report.page.body.contains("!```rust|code||"));
    let snippet = state.open(&report.converted[0]).unwrap();
    assert_eq!(snippet.content_type, "snippet");
    assert_eq!(snippet.body, "fn main() {}\n");
    assert!(snippet.kinds.contains(&"code".to_owned()));

    let again = state
        .save_with_conversion("p-test", report.page.rev, report.page.body.clone())
        .unwrap();
    assert!(again.converted.is_empty());
    assert!(again.failed.is_empty());
}

#[test]
fn auto_convert_reuses_snippet_on_retry() {
    let mut state = sample_state();
    let page = state.open("p-test").unwrap();
    let loose = "# Test\n\n!```rust|code\nfn main() {}\n```\n".to_owned();
    let first = state
        .save_with_conversion("p-test", page.rev, loose.clone())
        .unwrap();
    let second = state
        .save_with_conversion("p-test", first.page.rev, loose)
        .unwrap();
    assert_eq!(second.converted, first.converted);
    let snippets = state
        .list()
        .into_iter()
        .filter(|summary| summary.content_type == "snippet")
        .count();
    assert_eq!(snippets, 1, "retry must not create an orphan snippet");
    assert!(second.page.body.contains("!```rust|code||"));
}

#[test]
fn auto_convert_keeps_failed_fence_inline() {
    let mut state = sample_state();
    let page = state.open("p-test").unwrap();
    let body = "# Test\n\n!```ledger|bad kind\nx\n```\n".to_owned();
    let report = state
        .save_with_conversion("p-test", page.rev, body.clone())
        .unwrap();
    assert!(report.converted.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(state.open("p-test").unwrap().body, body);
}

#[test]
fn create_page_and_snippet() {
    let mut state = sample_state();
    let page = state
        .create_page(
            " New page ",
            "# New\n".to_owned(),
            vec!["a".to_owned(), "a".to_owned()],
            vec!["alias".to_owned()],
        )
        .unwrap();
    assert_eq!(page.title, "New page");
    assert_eq!(page.content_type, "page");
    assert_eq!(page.kinds, ["wiki"]);
    assert_eq!(page.tags, ["a"]);
    assert_eq!(page.id.len(), 64);
    assert!(page.id.bytes().all(|byte| byte.is_ascii_hexdigit()));

    let snippet = state
        .create_snippet(
            "Ledger",
            "2026-11-16 * x\n".to_owned(),
            Some("hledger".to_owned()),
            None,
            vec![],
        )
        .unwrap();
    assert_eq!(snippet.content_type, "snippet");
    assert_eq!(snippet.format.as_deref(), Some("hledger"));
    assert_eq!(snippet.language.as_deref(), Some("ledger"));
    assert_eq!(snippet.kinds, ["wiki", "ledger"]);
    assert_eq!(state.open(&page.id).unwrap().title, "New page");
    assert_eq!(state.open(&snippet.id).unwrap().title, "Ledger");
}

#[test]
fn create_page_with_preserves_daily_attributes_and_template_kind() {
    use crate::model::Attribute;
    use serde_json::json;

    let mut state = sample_state();
    let page = state
        .create_page_with(
            "2026-12-01",
            "# 2026-12-01\n\n".to_owned(),
            Vec::new(),
            Vec::new(),
            vec!["template".to_owned(), "wiki".to_owned()],
            vec![
                Attribute::new("wiki", "period", json!("daily")),
                Attribute::new("wiki", "date", json!("2026-12-01")),
                Attribute::new(
                    "wiki",
                    "template",
                    json!("3f2a9c1e00000000000000000000000000000000000000000000000000000001"),
                ),
                Attribute::new("user", "status", json!("active")),
            ],
        )
        .unwrap();
    assert_eq!(page.kinds, ["wiki", "template"]);
    let attribute = |content: &crate::model::Content, key: &str| {
        content
            .attributes
            .iter()
            .find(|attribute| attribute.namespace == "wiki" && attribute.key == key)
            .map(|attribute| attribute.value.clone())
    };
    assert_eq!(attribute(&page, "period"), Some(json!("daily")));
    assert_eq!(attribute(&page, "date"), Some(json!("2026-12-01")));
    assert_eq!(
        attribute(&page, "template"),
        Some(json!(
            "3f2a9c1e00000000000000000000000000000000000000000000000000000001"
        ))
    );

    let summary = state
        .list()
        .into_iter()
        .find(|summary| summary.id == page.id)
        .expect("new page in list");
    assert_eq!(summary.kinds, ["wiki", "template"]);
    assert_eq!(summary.attributes.len(), 4);
    assert!(summary.attributes.iter().any(|attribute| {
        attribute.namespace == "user"
            && attribute.key == "status"
            && attribute.value == json!("active")
    }));

    let workspace = state.workspace(&page.id).unwrap();
    assert_eq!(workspace.page.attributes, page.attributes);
    assert_eq!(workspace.info.attributes, page.attributes);
}

#[test]
fn create_page_with_rejects_invalid_kinds_and_empty_attribute_keys() {
    use crate::model::Attribute;
    use serde_json::json;

    let mut state = sample_state();
    let kind_error = state
        .create_page_with(
            "Bad kind",
            "body".to_owned(),
            Vec::new(),
            Vec::new(),
            vec!["bad kind".to_owned()],
            Vec::new(),
        )
        .unwrap_err();
    assert_eq!(kind_error.code, 400);

    let attribute_error = state
        .create_page_with(
            "Bad attribute",
            "body".to_owned(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![Attribute::new("wiki", "  ", json!("x"))],
        )
        .unwrap_err();
    assert_eq!(attribute_error.code, 400);
    assert!(
        state
            .list()
            .iter()
            .all(|summary| summary.title != "Bad kind" && summary.title != "Bad attribute")
    );
}

struct CreateNode {
    created: Arc<Mutex<Vec<Content>>>,
    next: u8,
}

impl CreateNode {
    fn new(created: Arc<Mutex<Vec<Content>>>) -> Self {
        Self { created, next: 0 }
    }
}

impl crate::backend::NodeBackend for CreateNode {
    fn dir(&self) -> &Path {
        Path::new("/tmp/create-node")
    }

    fn save_body(
        &mut self,
        _id: &str,
        _body: &str,
        _expected_body: &str,
    ) -> RpcResult<NodeSavedOperation> {
        Err(RpcError::unsupported("create-node"))
    }

    fn save_edits(
        &mut self,
        _request_id: &str,
        _operations: &[crate::write::SaveOperation],
    ) -> RpcResult<Vec<NodeSavedOperation>> {
        Err(RpcError::unsupported("create-node"))
    }

    fn create_content(&mut self, content: &Content) -> RpcResult<Content> {
        self.created
            .lock()
            .expect("created lock")
            .push(content.clone());
        // Model the node's reply: the created view keeps its kinds and
        // attributes and adds the node's token identities.
        self.next += 1;
        let mut installed = content.clone();
        installed.update_id = request_hex(self.next);
        installed.edit_token = request_hex(0x80 + self.next);
        installed.body_update_id = Some(installed.update_id.clone());
        Ok(installed)
    }

    fn delete_content(&mut self, _id: &str, _expected_body: &str) -> RpcResult<()> {
        Err(RpcError::unsupported("create-node"))
    }

    fn update_meta(
        &mut self,
        _id: &str,
        _expected_body: &str,
        _basis: &crate::backend::MetaBasis,
        _update: &crate::backend::MetaUpdate<'_>,
    ) -> RpcResult<NodeSavedOperation> {
        Err(RpcError::unsupported("create-node"))
    }

    fn search(&mut self, _query: &str) -> RpcResult<Vec<String>> {
        Err(RpcError::unsupported("create-node"))
    }

    fn fetch_content(&mut self, _id: &str) -> RpcResult<Content> {
        Err(RpcError::unsupported("create-node"))
    }

    fn write_unsupported(&self, method: &str) -> RpcError {
        RpcError::unsupported(method)
    }
}

#[test]
fn node_create_page_forwards_attributes_and_kinds_and_keeps_them() {
    use crate::model::Attribute;
    use serde_json::json;

    let created = Arc::new(Mutex::new(Vec::new()));
    let mut state =
        State::with_node_for_test(BTreeMap::new(), Box::new(CreateNode::new(created.clone())));

    // `create_page` still reaches the node with the default wiki kind.
    let plain = state
        .create_page("Plain", "plain\n".to_owned(), vec![], vec![])
        .unwrap();
    assert_eq!(plain.kinds, ["wiki"]);
    assert!(plain.attributes.is_empty());
    assert_eq!(plain.edit_token, request_hex(0x81));

    let requested = vec![
        Attribute::new("wiki", "period", json!("daily")),
        Attribute::new("wiki", "date", json!("2026-12-25")),
        Attribute::new("wiki", "template", json!("daily-template")),
        Attribute::new("user", "status", json!("active")),
    ];
    let page = state
        .create_page_with(
            "2026-12-25",
            "# 2026-12-25\n".to_owned(),
            Vec::new(),
            Vec::new(),
            vec!["template".to_owned()],
            requested.clone(),
        )
        .unwrap();

    let attribute = |attributes: &[Attribute], namespace: &str, key: &str| {
        attributes
            .iter()
            .find(|attribute| attribute.namespace == namespace && attribute.key == key)
            .map(|attribute| attribute.value.clone())
    };
    let check_daily = |attributes: &[Attribute]| {
        assert_eq!(
            attribute(attributes, "wiki", "period"),
            Some(json!("daily"))
        );
        assert_eq!(
            attribute(attributes, "wiki", "date"),
            Some(json!("2026-12-25"))
        );
        assert_eq!(
            attribute(attributes, "wiki", "template"),
            Some(json!("daily-template"))
        );
        assert_eq!(
            attribute(attributes, "user", "status"),
            Some(json!("active"))
        );
    };

    {
        let created = created.lock().expect("created lock");
        assert_eq!(created.len(), 2);
        assert_eq!(created[0].kinds, ["wiki"]);
        assert!(created[0].attributes.is_empty());
        assert_eq!(created[1].kinds, ["wiki", "template"]);
        check_daily(&created[1].attributes);
    }

    // The Content returned through the node backend keeps the attributes and
    // kinds the node echoed, and adds the node's token identities.
    assert_eq!(page.kinds, ["wiki", "template"]);
    check_daily(&page.attributes);
    assert_eq!(page.edit_token, request_hex(0x82));
    assert_eq!(page.update_id, request_hex(2));

    // The list Summary built from that stored Content keeps them too.
    let summary = state
        .list()
        .into_iter()
        .find(|summary| summary.id == page.id)
        .expect("the created page is listed");
    assert_eq!(summary.kinds, ["wiki", "template"]);
    check_daily(&summary.attributes);
    let plain_summary = state
        .list()
        .into_iter()
        .find(|summary| summary.id == plain.id)
        .expect("the plain page is listed");
    assert_eq!(plain_summary.kinds, ["wiki"]);
    assert!(plain_summary.attributes.is_empty());
}

#[test]
fn list_reports_outgoing_and_backlink_counts() {
    let a = Content::fixture("a", "page", "A", "[[b]] [[b]] [[missing]]\n".to_owned());
    let b = Content::fixture("b", "page", "B", "[[a]]\n".to_owned());
    let c = Content::fixture("c", "page", "C", "alone\n".to_owned());
    let state = State::from_contents(
        [(a.id.clone(), a), (b.id.clone(), b), (c.id.clone(), c)]
            .into_iter()
            .collect(),
    );
    let list = state.list();
    let summary = |id: &str| {
        list.iter()
            .find(|summary| summary.id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    assert_eq!(
        (summary("a").outgoing_count, summary("a").backlinks_count),
        (Some(1), Some(1))
    );
    assert_eq!(
        (summary("b").outgoing_count, summary("b").backlinks_count),
        (Some(1), Some(1))
    );
    assert_eq!(
        (summary("c").outgoing_count, summary("c").backlinks_count),
        (Some(0), Some(0))
    );
}

#[test]
fn list_counts_title_and_alias_backlinks_once_per_sender() {
    let mut target = Content::fixture("t", "page", "Target", "target body".to_owned());
    target.aliases = vec!["別名".to_owned()];
    let by_title = Content::fixture("a", "page", "A", "[[Target]] [[Target]]\n".to_owned());
    let by_alias = Content::fixture("b", "page", "B", "[[別名]]\n".to_owned());
    let state = State::from_contents(
        [
            (target.id.clone(), target),
            (by_title.id.clone(), by_title),
            (by_alias.id.clone(), by_alias),
        ]
        .into_iter()
        .collect(),
    );
    let list = state.list();
    let summary = |id: &str| {
        list.iter()
            .find(|summary| summary.id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    assert_eq!(
        (summary("t").outgoing_count, summary("t").backlinks_count),
        (Some(0), Some(2)),
        "the title and alias senders both count, once each"
    );
    assert_eq!(
        (summary("a").outgoing_count, summary("a").backlinks_count),
        (Some(1), Some(0)),
        "repeated title links resolve to one target"
    );
    assert_eq!(
        (summary("b").outgoing_count, summary("b").backlinks_count),
        (Some(1), Some(0))
    );
}

#[test]
fn fence_conversion_replaces_host_body_with_canonical_form() {
    let mut state = sample_state();
    let before = state.open("p-test").unwrap().body.clone();
    let report = state
        .convert_fence("p-test", FenceSelection::Index(0), None)
        .unwrap();
    assert_eq!(report.before_body, before);
    assert_eq!(report.snippet.body, "2026-11-16 * x\n");
    assert_eq!(report.snippet.format.as_deref(), Some("ledger"));
    assert_eq!(report.snippet.language.as_deref(), Some("ledger"));
    assert_eq!(report.snippet.kinds, ["wiki", "ledger"]);
    assert!(
        report
            .after_body
            .contains(&format!("!```ledger|ledger||{}", report.snippet.id))
    );
    assert!(!report.after_body.contains("2026-11-16 * x"));
    assert!(report.after_body.contains("before"));
    assert!(report.after_body.contains("after"));
    let page = state.open("p-test").unwrap();
    assert_eq!(page.rev, 2);
    assert_eq!(page.body, report.after_body);
    assert_eq!(
        state.open(&report.snippet.id).unwrap().body,
        report.snippet.body
    );
}

#[test]
fn converting_the_same_fence_or_unknown_span_does_not_mutate() {
    let mut state = sample_state();
    let report = state
        .convert_fence("p-test", FenceSelection::Index(0), None)
        .unwrap();
    let snapshot = state.open("p-test").unwrap();
    assert_eq!(
        state
            .convert_fence("p-test", FenceSelection::Index(0), None)
            .unwrap_err()
            .code,
        404
    );
    assert_eq!(state.open("p-test").unwrap().rev, snapshot.rev);
    assert_eq!(state.open("p-test").unwrap().body, snapshot.body);

    let blocks = scan_embedded_blocks(&state.open("p-test").unwrap().body).unwrap();
    let block = blocks.iter().find(|block| block.spec.id.is_some()).unwrap();
    let error = state
        .convert_fence(
            "p-test",
            FenceSelection::Span {
                start: block.start,
                end: block.end,
            },
            None,
        )
        .unwrap_err();
    assert_eq!(error.code, 400);
    assert_eq!(state.open("p-test").unwrap().rev, snapshot.rev);
    assert_eq!(
        state.open(&report.snippet.id).unwrap().body,
        report.snippet.body
    );
}

#[test]
fn conversion_keeps_every_explicit_kind() {
    let mut page = Content::fixture(
        "p-kinds",
        "page",
        "Kinds",
        "!```hledger|ledger,free\n2026-11-16 * x\n```\n".to_owned(),
    );
    page.updated_at = 1;
    let mut state = State::from_contents([(page.id.clone(), page)].into_iter().collect());
    let report = state
        .convert_fence("p-kinds", FenceSelection::Index(0), None)
        .unwrap();
    assert_eq!(report.snippet.kinds, ["wiki", "ledger", "free"]);
    assert!(
        report
            .after_body
            .contains(&format!("hledger|ledger,free||{}", report.snippet.id))
    );
}

#[test]
fn conversion_changes_only_the_selected_loose_fence() {
    let body = "# Host\n\nintro\n\n!```rust|code\nfn one() {}\n```\n\nmiddle\n\n!```hledger|ledger,free\n2026-11-16 * x\n```\n\noutro\n";
    let mut page = Content::fixture("p-host", "page", "Host", body.to_owned());
    page.updated_at = 1;
    let mut state = State::from_contents([(page.id.clone(), page)].into_iter().collect());

    let first = state
        .convert_fence(
            "p-host",
            FenceSelection::Index(0),
            Some("Rust one".to_owned()),
        )
        .unwrap();
    assert_eq!(first.snippet.title, "Rust one");
    assert_eq!(first.snippet.body, "fn one() {}\n");
    assert_eq!(first.snippet.format.as_deref(), Some("rust"));
    assert_eq!(first.snippet.language.as_deref(), Some("rust"));
    assert_eq!(first.snippet.kinds, ["wiki", "code"]);
    let first_canonical = format!("!```rust|code||{}\n```\n", first.snippet.id);
    let expected = body.replacen("!```rust|code\nfn one() {}\n```\n", &first_canonical, 1);
    assert_eq!(first.after_body, expected);
    // The untouched loose fence and all surrounding host text survive.
    assert!(first.after_body.contains("intro\n\n"));
    assert!(first.after_body.contains("middle\n\n"));
    assert!(first.after_body.contains("outro\n"));
    assert!(
        first
            .after_body
            .contains("!```hledger|ledger,free\n2026-11-16 * x\n```\n")
    );

    let second = state
        .convert_fence("p-host", FenceSelection::Index(0), None)
        .unwrap();
    assert_eq!(second.snippet.body, "2026-11-16 * x\n");
    assert_eq!(second.snippet.format.as_deref(), Some("hledger"));
    assert_eq!(second.snippet.language.as_deref(), Some("ledger"));
    assert_eq!(second.snippet.kinds, ["wiki", "ledger", "free"]);
    let second_canonical = format!("!```hledger|ledger,free||{}\n```\n", second.snippet.id);
    assert!(second.after_body.contains(&first_canonical));
    assert!(second.after_body.contains(&second_canonical));
    assert!(!second.after_body.contains("!```rust|code\nfn one"));
    assert!(second.after_body.contains("middle\n\n"));
    assert_eq!(state.open("p-host").unwrap().rev, 3);
    assert_eq!(state.open("p-host").unwrap().body, second.after_body);
    assert_eq!(state.open(&first.snippet.id).unwrap().body, "fn one() {}\n");
}

#[test]
fn workspace_returns_all_embeds_in_order() {
    let mut page = Content::fixture(
        "p-multi",
        "page",
        "Multi",
        "!```ledger||aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n```\n\nbetween\n\n!```ledger||bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n```\n\nafter\n".to_owned(),
    );
    page.updated_at = 1;
    let snippet_a = Content::fixture(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "snippet",
        "A",
        "a\n".to_owned(),
    );
    let snippet_b = Content::fixture(
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "snippet",
        "B",
        "b\n".to_owned(),
    );
    let state = State::from_contents(
        [page, snippet_a, snippet_b]
            .into_iter()
            .map(|content| (content.id.clone(), content))
            .collect(),
    );
    let workspace = state.workspace("p-multi").unwrap();
    assert_eq!(workspace.embeds.len(), 2);
    assert_eq!(workspace.embeds[0].snippet.title, "A");
    assert_eq!(workspace.embeds[1].snippet.title, "B");
    assert!(
        workspace.embeds[1]
            .before
            .iter()
            .any(|line| line == "between")
    );
    assert!(workspace.after.iter().any(|line| line == "after"));
}

#[test]
fn workspace_keeps_the_gui_contract_shape() {
    let state = State::fixture_state();
    let value = serde_json::to_value(state.workspace("p-home").unwrap()).unwrap();
    let keys = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [
            "after", "before", "embeds", "info", "links", "outline", "page", "recent", "related",
            "snippet"
        ]
    );
    let link_keys = value["links"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(link_keys, ["backlinks", "outgoing", "two_hop"]);
    assert_eq!(value["page"]["type"], "page");
    assert_eq!(value["snippet"]["type"], "snippet");
    assert!(value["outline"].as_array().unwrap().len() >= 2);
    assert!(value["info"]["word_count"].as_u64().unwrap() > 0);
    assert!(value["recent"].as_array().unwrap().len() <= 8);
    assert_eq!(state.workspace("missing").unwrap_err().code, 404);
}

#[test]
fn workspace_info_carries_the_page_attributes() {
    let mut page = Content::fixture("p-attrs", "page", "Attrs", "body\n".to_owned());
    page.created_at = 1_766_000_000_000_000;
    page.updated_at = 1_766_010_000_000_000;
    page.attributes
        .push(Attribute::new("user", "status", json!("進行中")));
    page.attributes
        .push(Attribute::new("user", "due", json!("2026-12-27")));
    page.attributes
        .push(Attribute::new("attachment", "hash", json!("deadbeef")));
    let state = State::from_contents([(page.id.clone(), page)].into_iter().collect());
    let workspace = state.workspace("p-attrs").unwrap();
    assert_eq!(
        workspace.info.attributes,
        state.open("p-attrs").unwrap().attributes
    );
    let value = serde_json::to_value(&workspace).unwrap();
    let attributes = value["info"]["attributes"].as_array().unwrap();
    assert_eq!(attributes.len(), 3);
    assert_eq!(attributes[0]["namespace"], "user");
    assert_eq!(attributes[0]["key"], "status");
    assert_eq!(attributes[0]["value"], "進行中");
    assert_eq!(attributes[1]["key"], "due");
    assert_eq!(attributes[2]["namespace"], "attachment");
    assert_eq!(workspace.info.created_at, 1_766_000_000_000_000);
    assert_eq!(workspace.info.updated_at, 1_766_010_000_000_000);
    assert_eq!(value["info"]["created_at"], 1_766_000_000_000_000i64);
    assert_eq!(value["info"]["updated_at"], 1_766_010_000_000_000i64);
}

#[test]
fn search_requires_the_node_backend() {
    let mut state = State::fixture_state();
    let error = state.search("電気").unwrap_err();
    assert_eq!(error.code, 503);
}

#[test]
fn delete_removes_content() {
    let mut state = sample_state();
    let created = state
        .create_page("Gone", "bye\n".to_owned(), vec![], vec![])
        .unwrap();
    let deleted = state.delete(&created.id).unwrap();
    assert_eq!(deleted.id, created.id);
    assert_eq!(state.open(&created.id).unwrap_err().code, 404);
    assert_eq!(state.delete(&created.id).unwrap_err().code, 404);
    assert!(!state.list().iter().any(|item| item.id == created.id));
}

#[test]
fn save_reports_structured_conflict_and_keeps_content() {
    let mut state = sample_state();
    let error = state.save("p-test", 99, "nope\n".to_owned()).unwrap_err();
    assert_eq!(error.code, 409);
    let data = error.data.unwrap();
    assert_eq!(data["type"], "revision_conflict");
    assert_eq!(data["provided_rev"], 99);
    assert_eq!(data["current_rev"], 1);
    assert_eq!(
        state.open("p-test").unwrap().body,
        "# Test\n\nbefore\n\n!```ledger\n2026-11-16 * x\n```\n\nafter\n"
    );

    let saved = state.save("p-test", 1, "# changed\n".to_owned()).unwrap();
    assert_eq!(saved.rev, 2);
    assert_eq!(state.open("p-test").unwrap().body, "# changed\n");
}

#[test]
fn conflicts_is_a_placeholder_with_current_rev() {
    let state = sample_state();
    let value = state.conflicts("p-test").unwrap();
    assert_eq!(value["supported"], true);
    assert_eq!(value["rev"], 1);
    assert_eq!(value["type"], "content_snapshot");
    assert_eq!(value["fields"].as_array().unwrap().len(), 4);
    assert_eq!(state.conflicts("missing").unwrap_err().code, 404);
}

#[test]
fn transclude_wrapper_rejects_depth_above_three() {
    let state = sample_state();
    assert_eq!(state.transclude("p-test", 4).unwrap_err().code, 400);
    assert!(state.transclude("p-test", 3).is_ok());
}

#[test]
fn watch_generation_advances_on_mutation() {
    let mut state = State::fixture_state();
    let generation = state.current_generation();
    let watch = state.watch_handle();
    let waiter = std::thread::spawn(move || {
        let (lock, changed) = &*watch;
        let mut current = lock.lock().unwrap();
        while *current == generation {
            let (next, _) = changed
                .wait_timeout(current, Duration::from_secs(2))
                .unwrap();
            current = next;
        }
        *current
    });
    std::thread::sleep(Duration::from_millis(20));
    state
        .mutate(|contents| {
            contents
                .get_mut("p-home")
                .unwrap()
                .tags
                .push("watch".to_owned());
            Ok(())
        })
        .unwrap();
    assert!(waiter.join().unwrap() > generation);
}

#[test]
fn save_conflict_exposes_field_candidates() {
    let mut state = State::fixture_state();
    let current = state.open("p-home").unwrap();
    let error = state
        .save("p-home", current.rev.saturating_sub(1), "mine\n".to_owned())
        .unwrap_err();
    assert_eq!(error.code, 409);
    let conflict = state.conflicts("p-home").unwrap();
    assert_eq!(conflict["type"], "revision_conflict");
    let field = &conflict["fields"][0];
    assert_eq!(field["field"]["type"], "body");
    assert_eq!(field["provided"], "mine\n");
    assert_eq!(field["current"], current.body);
    state
        .save("p-home", current.rev, "merged\n".to_owned())
        .unwrap();
    assert_eq!(
        state.conflicts("p-home").unwrap()["type"],
        "content_snapshot"
    );
}

#[test]
fn metadata_conflict_reports_title_and_tags() {
    let mut state = State::fixture_state();
    let current = state.open("p-home").unwrap();
    let error = state
        .update_meta(
            "p-home",
            Some(current.rev.saturating_sub(1)),
            Some("mine".to_owned()),
            Some(vec!["mine".to_owned()]),
            None,
        )
        .unwrap_err();
    assert_eq!(error.code, 409);
    let conflict = state.conflicts("p-home").unwrap();
    let fields = conflict["fields"].as_array().unwrap();
    assert!(fields.iter().any(|field| field["field"]["type"] == "title"));
    assert!(fields.iter().any(|field| field["field"]["type"] == "tags"));
    assert_eq!(fields[0]["provided"], "mine");
}

#[test]
fn status_counts_all_content_types() {
    let state = sample_state();
    let status = state.status();
    assert!(status.get("backend").is_none());
    assert!(status.get("persistence").is_none());
    assert_eq!(status["contents"]["total"], 1);
    assert_eq!(status["contents"]["pages"], 1);
    assert_eq!(status["contents"]["snippets"], 0);
    assert!(status["version"].as_str().unwrap().contains('.'));
}

fn tiny_png(width: u32, height: u32) -> Vec<u8> {
    let mut png = vec![0u8; 33];
    png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    png[12..16].copy_from_slice(b"IHDR");
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    png
}

#[test]
fn node_attachment_put_with_same_hash_creates_separate_contents_and_derives_dimensions() {
    let node = Arc::new(Mutex::new(FakeAttachmentNodeState::default()));
    let mut state = State::with_node_for_test(
        BTreeMap::new(),
        Box::new(AttachmentNode::new(Arc::clone(&node))),
    );
    let png = tiny_png(10, 20);
    // Client-supplied dimensions disagree with the actual PNG header and must
    // be ignored.
    let created = state
        .attachment_put("first.png", "image/png", &png, Some(999), Some(888))
        .unwrap();
    let binding = created
        .attributes
        .iter()
        .find(|attribute| attribute.key == "binding")
        .and_then(|attribute| attribute.value.as_str())
        .unwrap()
        .to_owned();
    let second = state
        .attachment_put("second.jpg", "image/jpeg", &png, Some(5), Some(6))
        .unwrap();
    assert_ne!(second.id, created.id);
    assert_eq!(second.content_type, "attachment");
    assert_eq!(second.kinds, created.kinds);
    assert_eq!(second.body, created.body);
    assert_eq!(second.title, "second.jpg");
    assert_eq!(second.rev, 1);
    let attr = |content: &Content, key: &str| {
        content
            .attributes
            .iter()
            .find(|attribute| attribute.namespace == "attachment" && attribute.key == key)
            .map(|attribute| attribute.value.clone())
    };
    for content in [&created, &second] {
        assert_eq!(attr(content, "width"), Some(json!(10)));
        assert_eq!(attr(content, "height"), Some(json!(20)));
    }
    assert_eq!(attr(&second, "name"), Some(json!("second.jpg")));
    assert_eq!(attr(&second, "media_type"), Some(json!("image/jpeg")));
    assert_eq!(attr(&created, "binding"), Some(json!(binding)));
    assert_ne!(attr(&created, "binding"), attr(&second, "binding"));
    assert_eq!(state.attachment_get(&created.id).unwrap(), png);
    assert_eq!(state.attachment_get(&second.id).unwrap(), png);
    assert_eq!(node.lock().unwrap().originals.len(), 2);
}

#[test]
fn list_and_workspace_share_resolved_link_counts() {
    let mut target = Content::fixture("t", "page", "Target", "target\n".to_owned());
    target.aliases = vec!["別名".to_owned()];
    let by_title = Content::fixture(
        "a",
        "page",
        "A",
        "[[Target#sec]] [[Target]] ![[t]]\n".to_owned(),
    );
    let by_alias = Content::fixture("b", "page", "B", "[[別名]]\n".to_owned());
    let self_link = Content::fixture("s", "page", "Self", "[[s]]\n".to_owned());
    let ambiguous_one = Content::fixture("d1", "page", "Dup", "\n".to_owned());
    let ambiguous_two = Content::fixture("d2", "page", "Dup", "\n".to_owned());
    let to_ambiguous = Content::fixture("e", "page", "E", "[[Dup]]\n".to_owned());
    let state = State::from_contents(
        [
            (target.id.clone(), target),
            (by_title.id.clone(), by_title),
            (by_alias.id.clone(), by_alias),
            (self_link.id.clone(), self_link),
            (ambiguous_one.id.clone(), ambiguous_one),
            (ambiguous_two.id.clone(), ambiguous_two),
            (to_ambiguous.id.clone(), to_ambiguous),
        ]
        .into_iter()
        .collect(),
    );
    let list = state.list();
    for summary in &list {
        let workspace = state.workspace(&summary.id).unwrap();
        assert_eq!(
            summary.outgoing_count,
            Some(workspace.links.outgoing.len()),
            "outgoing mismatch for {}",
            summary.id
        );
        assert_eq!(
            summary.backlinks_count,
            Some(workspace.links.backlinks.len()),
            "backlink mismatch for {}",
            summary.id
        );
    }
    let summary = |id: &str| list.iter().find(|item| item.id == id).unwrap();
    // Title, alias and `#fragment` all resolve; the embed does not count.
    assert_eq!(summary("t").backlinks_count, Some(2));
    assert_eq!(summary("a").outgoing_count, Some(1));
    // A self-link is outgoing but never a backlink.
    assert_eq!(summary("s").outgoing_count, Some(1));
    assert_eq!(summary("s").backlinks_count, Some(0));
    // An ambiguous title resolves to nothing.
    assert_eq!(summary("e").outgoing_count, Some(0));
    assert_eq!(summary("d1").backlinks_count, Some(0));

    // The provider reads the same workspace links.
    let value = crate::provider::call(
        &state,
        "wiki/links",
        &json!({"id": "t", "include": ["backlinks"]}),
    )
    .unwrap();
    assert_eq!(
        value["data"]["backlinks"]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn workspace_two_hop_includes_missing_shared_targets_and_missing_children() {
    let root = Content::fixture("p1", "page", "Root", "[[Ghost]]\n".to_owned());
    let other = Content::fixture("p2", "page", "Other", "[[Ghost]]\n".to_owned());
    let via = Content::fixture("p3", "page", "Via", "[[Root]] [[Fresh]]\n".to_owned());
    let state = State::from_contents(
        [
            (root.id.clone(), root),
            (other.id.clone(), other),
            (via.id.clone(), via),
        ]
        .into_iter()
        .collect(),
    );
    let workspace = state.workspace("p1").unwrap();
    let shared = workspace
        .links
        .two_hop
        .iter()
        .find(|hop| hop.via.id == "missing:Ghost")
        .expect("a shared uncreated title is a 2-hop anchor");
    assert_eq!(shared.via.title, "Ghost");
    assert_eq!(shared.target.id, "p2");
    let fresh = workspace
        .links
        .two_hop
        .iter()
        .find(|hop| hop.target.id == "missing:Fresh")
        .expect("a missing target survives through an incoming neighbor");
    assert_eq!(fresh.via.id, "p3");
    assert_eq!(fresh.target.title, "Fresh");
    // Lists keep counting only resolved Content.
    let root_summary = state
        .list()
        .into_iter()
        .find(|summary| summary.id == "p1")
        .unwrap();
    assert_eq!(root_summary.outgoing_count, Some(0));
}

#[test]
fn links_provider_serializes_missing_nodes_and_marks_partial() {
    let root = Content::fixture("p1", "page", "Root", "[[Ghost]]\n".to_owned());
    let other = Content::fixture("p2", "page", "Other", "[[Ghost]]\n".to_owned());
    let via = Content::fixture("p3", "page", "Via", "[[Root]] [[Fresh]]\n".to_owned());
    let state = State::from_contents(
        [
            (root.id.clone(), root),
            (other.id.clone(), other),
            (via.id.clone(), via),
        ]
        .into_iter()
        .collect(),
    );
    let value = crate::provider::call(
        &state,
        "wiki/links",
        &json!({"id": "p1", "include": ["two_hop"]}),
    )
    .unwrap();
    let items = value["data"]["two_hop"]["items"].as_array().unwrap();
    let missing_via = items
        .iter()
        .find(|item| item["via"]["id"].is_null())
        .expect("a shared uncreated title is a missing via");
    assert_eq!(missing_via["via"]["title"], "Ghost");
    assert_eq!(missing_via["via"]["missing"], true);
    assert_eq!(missing_via["target"]["id"], "p2");
    assert_eq!(missing_via["target"]["missing"], false);
    let missing_target = items
        .iter()
        .find(|item| item["target"]["missing"] == true)
        .expect("a missing target survives through an incoming neighbor");
    assert!(missing_target["target"]["id"].is_null());
    assert!(missing_target["target"]["content_type"].is_null());
    assert_eq!(missing_target["target"]["excerpt"], "");
    assert_eq!(missing_target["target"]["title"], "Fresh");
    assert_eq!(missing_target["via"]["id"], "p3");
    assert_eq!(value["partial"], false);
    let display = value["display"].as_str().unwrap();
    assert!(display.contains("[[Ghost]]"), "{display}");
    assert!(display.contains("[[p3|Via]]"), "{display}");
    assert!(display.contains("[[Fresh]]"), "{display}");

    let limited = crate::provider::call(
        &state,
        "wiki/links",
        &json!({"id": "p1", "include": ["two_hop"], "limit": 1}),
    )
    .unwrap();
    assert_eq!(limited["partial"], true);
    assert_eq!(
        limited["data"]["two_hop"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(limited["data"]["two_hop"]["total"].as_u64().unwrap() > 1);
    assert!(limited["display"].as_str().unwrap().contains("…他 "));
}

fn survey_contents() -> Vec<Content> {
    vec![
        Content::fixture(
            "example",
            "page",
            "例1",
            "[[Obsidian]]から[[Merge]]してきた[[Content]]\n".to_owned(),
        ),
        Content::fixture(
            "merge",
            "page",
            "Merge",
            "[[P1]] [[P2]] [[P3]]\n".to_owned(),
        ),
        Content::fixture("p1", "page", "P1", String::new()),
        Content::fixture("p2", "page", "P2", String::new()),
        Content::fixture("p3", "page", "P3", String::new()),
        Content::fixture("obs1", "page", "Obsidian", String::new()),
        Content::fixture("obs2", "page", "Obsidian", String::new()),
    ]
}

fn survey_state() -> State {
    State::from_contents(
        survey_contents()
            .into_iter()
            .map(|content| (content.id.clone(), content))
            .collect(),
    )
}

#[test]
fn workspace_two_hop_matches_the_survey_example() {
    let state = survey_state();
    let example = state.workspace("example").unwrap();
    let hops: Vec<(&str, &str)> = example
        .links
        .two_hop
        .iter()
        .map(|hop| (hop.via.id.as_str(), hop.target.id.as_str()))
        .collect();
    assert_eq!(
        hops,
        vec![("merge", "p1"), ("merge", "p2"), ("merge", "p3")],
        "all three pages linked from Merge are 2-hop from 例1 via Merge"
    );
    assert!(
        example
            .links
            .two_hop
            .iter()
            .all(|hop| hop.via.title == "Merge")
    );
    assert!(
        example.links.two_hop.iter().all(|hop| {
            !matches!(hop.via.id.as_str(), "obs1" | "obs2")
                && !matches!(hop.target.id.as_str(), "obs1" | "obs2")
                && hop.via.id != "missing:Obsidian"
                && hop.target.id != "missing:Obsidian"
        }),
        "the two same-title Obsidian pages never resolve: {:?}",
        example.links.two_hop
    );
    // The public link lists stay resolved-Content only: `[[Content]]` is a
    // 2-hop graph node but not an outgoing entry of the workspace API.
    let outgoing: Vec<&str> = example
        .links
        .outgoing
        .iter()
        .map(|summary| summary.id.as_str())
        .collect();
    assert_eq!(outgoing, vec!["merge"]);

    let merge = state.workspace("merge").unwrap();
    let content = merge
        .links
        .two_hop
        .iter()
        .find(|hop| hop.target.id == "missing:Content")
        .expect("例1 reaches Content, which was never created");
    assert_eq!(content.via.id, "example");
    assert_eq!(content.target.title, "Content");
    assert_eq!(merge.links.two_hop.len(), 1);

    let obsidian = state.workspace("obs1").unwrap();
    assert!(
        obsidian.links.two_hop.is_empty(),
        "{:?}",
        obsidian.links.two_hop
    );
    assert!(obsidian.links.backlinks.is_empty());
}

#[test]
fn workspace_two_hop_matches_wiki_core_link_graph_on_the_same_fixture() {
    let contents = survey_contents();
    let state = State::from_contents(
        contents
            .iter()
            .cloned()
            .map(|content| (content.id.clone(), content))
            .collect(),
    );
    let pages = contents
        .iter()
        .map(|content| harmion_wiki_core::PageRef {
            id: content.id.clone(),
            title: content.title.clone(),
            updated_at: content.updated_at,
            aliases: content.aliases.clone(),
            content_type: content.content_type.clone(),
            created_at: content.created_at,
        })
        .collect();
    let bodies: BTreeMap<String, String> = contents
        .iter()
        .map(|content| (content.id.clone(), content.body.clone()))
        .collect();
    let graph = harmion_wiki_core::LinkGraph::new(pages, &bodies);
    for content in &contents {
        let mut server: Vec<(String, String)> = state
            .workspace(&content.id)
            .unwrap()
            .links
            .two_hop
            .into_iter()
            .map(|hop| (hop.via.id, hop.target.id))
            .collect();
        let mut core: Vec<(String, String)> = graph
            .related(&content.id, usize::MAX)
            .into_iter()
            .map(|entry| (entry.via, entry.page))
            .collect();
        server.sort();
        core.sort();
        assert_eq!(
            server, core,
            "wiki-server and wiki-core disagree on 2-hop for {}",
            content.id
        );
    }
}

#[test]
fn workspace_links_match_wiki_core_for_aliases_bare_ids_content_types_and_missing() {
    let target_id = "a".repeat(64);
    let mut target = Content::fixture(&target_id, "page", "Target", "target\n".to_owned());
    target.aliases = vec!["別名".to_owned(), "Unique".to_owned()];
    target.created_at = 10;
    let mut other = Content::fixture("other", "page", "Other", "other\n".to_owned());
    other.aliases = vec!["別名".to_owned()];
    other.created_at = 20;
    let snippet = Content::fixture("snip", "snippet", "Target", "[[Target]]\n".to_owned());
    let attachment = Content::fixture("att", "attachment", "Image", String::new());
    let source = Content::fixture(
        "source",
        "page",
        "Source",
        format!(
            "[[別名]] [[Unique]] [[{target_id}]] [[id:{target_id}]] [[id:att]] [[Image]] [[Ghost]] ![[id:{target_id}]]\n"
        ),
    );
    let contents = vec![target, other, snippet, attachment, source];
    let state = State::from_contents(
        contents
            .iter()
            .cloned()
            .map(|content| (content.id.clone(), content))
            .collect(),
    );
    let pages = contents
        .iter()
        .map(|content| harmion_wiki_core::PageRef {
            id: content.id.clone(),
            title: content.title.clone(),
            updated_at: content.updated_at,
            aliases: content.aliases.clone(),
            content_type: content.content_type.clone(),
            created_at: content.created_at,
        })
        .collect();
    let bodies: BTreeMap<String, String> = contents
        .iter()
        .map(|content| (content.id.clone(), content.body.clone()))
        .collect();
    let graph = harmion_wiki_core::LinkGraph::new(pages, &bodies);

    assert_eq!(graph.resolve("Unique").as_deref(), Some(target_id.as_str()));
    assert_eq!(graph.resolve("別名"), None);
    assert_eq!(graph.resolve("Image"), None);
    assert_eq!(graph.resolve("att").as_deref(), Some("att"));
    assert_eq!(
        graph.resolve(&target_id).as_deref(),
        Some(target_id.as_str())
    );
    assert_eq!(
        graph.resolve_node("Ghost").as_deref(),
        Some("missing:Ghost")
    );

    for content in &contents {
        let workspace = state.workspace(&content.id).unwrap();
        let server_out: Vec<String> = workspace
            .links
            .outgoing
            .iter()
            .map(|summary| summary.id.clone())
            .collect();
        assert_eq!(
            server_out,
            graph.outgoing(&content.id),
            "outgoing mismatch for {}",
            content.id
        );
        let server_back: Vec<String> = workspace
            .links
            .backlinks
            .iter()
            .map(|summary| summary.id.clone())
            .collect();
        assert_eq!(
            server_back,
            graph.backlinks(&content.id),
            "backlink mismatch for {}",
            content.id
        );
        let server_two: Vec<(String, String)> = workspace
            .links
            .two_hop
            .into_iter()
            .map(|hop| (hop.via.id, hop.target.id))
            .collect();
        let core_two: Vec<(String, String)> = graph
            .two_hop(&content.id)
            .into_iter()
            .map(|hop| (hop.via, hop.target))
            .collect();
        assert_eq!(server_two, core_two, "2-hop mismatch for {}", content.id);
    }
    let source = state.workspace("source").unwrap();
    assert_eq!(
        source
            .links
            .outgoing
            .iter()
            .map(|summary| summary.id.as_str())
            .collect::<Vec<_>>(),
        vec![target_id.as_str(), "att"]
    );
    assert!(
        source
            .links
            .two_hop
            .iter()
            .any(|hop| hop.via.id == target_id && hop.target.id == "snip")
    );
}

#[test]
fn list_orders_by_updated_at_newest_first_and_carries_the_timestamp() {
    let mut first = Content::fixture("a", "page", "First", "first\n".to_owned());
    first.updated_at = 100;
    let mut second = Content::fixture("b", "page", "Second", "second\n".to_owned());
    second.updated_at = 300;
    let mut third = Content::fixture("c", "page", "Third", "third\n".to_owned());
    third.updated_at = 200;
    let mut state = State::from_contents(
        [
            (first.id.clone(), first),
            (second.id.clone(), second),
            (third.id.clone(), third),
        ]
        .into_iter()
        .collect(),
    );
    let list = state.list();
    assert_eq!(
        list.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
        vec!["b", "c", "a"]
    );
    assert_eq!(list[0].updated_at, 300);
    assert_eq!(list[1].updated_at, 200);

    // A save moves the edited page to the front on the next list.
    let saved = state.save("a", 1, "edited\n".to_owned()).unwrap();
    assert!(saved.updated_at > 300);
    let list = state.list();
    assert_eq!(list[0].id, "a");
    assert_eq!(list[0].updated_at, saved.updated_at);
}

#[test]
fn attachment_put_enforces_the_10_mib_limit() {
    let node = Arc::new(Mutex::new(FakeAttachmentNodeState::default()));
    let mut state = State::with_node_for_test(
        BTreeMap::new(),
        Box::new(AttachmentNode::new(Arc::clone(&node))),
    );
    let exact = vec![7u8; MAX_ATTACHMENT_BYTES];
    let accepted = state
        .attachment_put("exact.png", "image/png", &exact, None, None)
        .unwrap();
    assert_eq!(
        state.attachment_get(&accepted.id).unwrap().len(),
        MAX_ATTACHMENT_BYTES
    );
    let over = vec![7u8; MAX_ATTACHMENT_BYTES + 1];
    let error = state
        .attachment_put("over.png", "image/png", &over, None, None)
        .unwrap_err();
    assert_eq!(error.code, 413);
    assert!(error.message.contains("10 MiB"), "{}", error.message);
}

#[test]
fn attachment_get_rejects_missing_non_attachment_and_corrupt_bytes() {
    let node = Arc::new(Mutex::new(FakeAttachmentNodeState::default()));
    let page = Content::fixture("p-home", "page", "Home", "body\n".to_owned());
    let mut state = State::with_node_for_test(
        [(page.id.clone(), page.clone())].into_iter().collect(),
        Box::new(AttachmentNode::new(Arc::clone(&node))),
    );
    assert_eq!(state.attachment_get("missing").unwrap_err().code, 404);
    node.lock()
        .unwrap()
        .originals
        .insert(page.id.clone(), b"not an attachment".to_vec());
    let error = state.attachment_get(&page.id).unwrap_err();
    assert_eq!(error.code, 400);
    assert!(error.message.contains("attachment.hash"));

    let png = tiny_png(1, 1);
    let created = state
        .attachment_put("a.png", "image/png", &png, None, None)
        .unwrap();
    node.lock()
        .unwrap()
        .originals
        .insert(created.id.clone(), b"corrupt".to_vec());
    let error = state.attachment_get(&created.id).unwrap_err();
    assert_eq!(error.code, 500);
    assert!(error.message.contains("hash verification"));
    node.lock().unwrap().originals.remove(&created.id);
    let error = state.attachment_get(&created.id).unwrap_err();
    assert_eq!(error.code, 404);
    assert!(error.message.contains("not available"));

    // A content with attachment kind but no hash attribute is rejected.
    let mut broken = created.clone();
    broken.id = "broken".to_owned();
    broken.attributes.clear();
    node.lock()
        .unwrap()
        .originals
        .insert(broken.id.clone(), png.clone());
    state
        .mutate(|contents| {
            contents.insert(broken.id.clone(), broken.clone());
            Ok(())
        })
        .unwrap();
    let error = state.attachment_get("broken").unwrap_err();
    assert_eq!(error.code, 400);
    assert!(error.message.contains("attachment.hash"));
}

#[test]
fn attachment_get_requires_a_matching_binding_and_a_valid_hash() {
    let node = Arc::new(Mutex::new(FakeAttachmentNodeState::default()));
    let mut state = State::with_node_for_test(
        BTreeMap::new(),
        Box::new(AttachmentNode::new(Arc::clone(&node))),
    );
    let png = tiny_png(3, 4);
    let created = state
        .attachment_put("a.png", "image/png", &png, None, None)
        .unwrap();

    // Any kind may own an original: removing kind=attachment does not hide it.
    let mut page = created.clone();
    page.kinds = vec!["wiki".to_owned()];
    page.content_type = "page".to_owned();
    state
        .mutate(|contents| {
            contents.insert(page.id.clone(), page.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(state.attachment_get(&created.id).unwrap(), png);

    // A copied hash without the matching binding is rejected.
    let mut wrong_binding = page.clone();
    for attribute in &mut wrong_binding.attributes {
        if attribute.key == "binding" {
            attribute.value = json!("00".repeat(32));
        }
    }
    state
        .mutate(|contents| {
            contents.insert(wrong_binding.id.clone(), wrong_binding.clone());
            Ok(())
        })
        .unwrap();
    let error = state.attachment_get(&created.id).unwrap_err();
    assert_eq!(error.code, 500);
    assert!(error.message.contains("binding verification"));

    // A malformed attachment.hash is rejected.
    let mut bad_hash = page.clone();
    for attribute in &mut bad_hash.attributes {
        if attribute.key == "hash" {
            attribute.value = json!("not-a-hash");
        }
    }
    state
        .mutate(|contents| {
            contents.insert(bad_hash.id.clone(), bad_hash.clone());
            Ok(())
        })
        .unwrap();
    let error = state.attachment_get(&created.id).unwrap_err();
    assert_eq!(error.code, 500);
    assert!(error.message.contains("invalid hash"));
}

#[test]
fn attachment_put_rpc_round_trip_via_dispatch() {
    let node = Arc::new(Mutex::new(FakeAttachmentNodeState::default()));
    let state = Arc::new(Mutex::new(State::with_node_for_test(
        BTreeMap::new(),
        Box::new(AttachmentNode::new(Arc::clone(&node))),
    )));
    let png = tiny_png(16, 9);
    let data = BASE64.encode(&png);
    let put = crate::serve::Request {
        id: 1,
        method: "attachment_put".to_owned(),
        params: json!({
            "name": "rpc.png",
            "media_type": "image/png",
            "data": data,
        }),
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let response = crate::serve::dispatch(&state, put, &stop);
    let result = response
        .get("result")
        .cloned()
        .expect("attachment_put result");
    assert_eq!(result["type"], "attachment");
    assert!(
        result["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|attribute| attribute["key"] == "width")
    );
    let id = result["id"].as_str().unwrap().to_owned();
    let get = crate::serve::Request {
        id: 2,
        method: "attachment_get".to_owned(),
        params: json!({"id": id}),
    };
    let response = crate::serve::dispatch(&state, get, &stop);
    let result = response
        .get("result")
        .cloned()
        .expect("attachment_get result");
    assert_eq!(result["data"], data);
    assert_eq!(result["media_type"], "image/png");
}

#[test]
fn attachment_gc_rpc_via_dispatch() {
    let node = Arc::new(Mutex::new(FakeAttachmentNodeState::default()));
    let state = Arc::new(Mutex::new(State::with_node_for_test(
        BTreeMap::new(),
        Box::new(AttachmentNode::new(Arc::clone(&node))),
    )));
    let png = tiny_png(5, 5);
    let hash = crate::attachments::sha256_hex(&png);
    let put = crate::serve::Request {
        id: 1,
        method: "attachment_put".to_owned(),
        params: json!({
            "name": "rpc.png",
            "media_type": "image/png",
            "data": BASE64.encode(&png),
        }),
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let response = crate::serve::dispatch(&state, put, &stop);
    let result = response
        .get("result")
        .cloned()
        .expect("attachment_put result");
    let id = result["id"].as_str().unwrap().to_owned();
    let live_gc = crate::serve::Request {
        id: 2,
        method: "attachment_gc".to_owned(),
        params: json!({}),
    };
    let response = crate::serve::dispatch(&state, live_gc, &stop);
    let result = response
        .get("result")
        .cloned()
        .expect("attachment_gc result");
    assert_eq!(result["removed"], json!([]));
    assert_eq!(result["referenced"], json!([hash]));

    let delete = crate::serve::Request {
        id: 3,
        method: "delete".to_owned(),
        params: json!({"id": id}),
    };
    let response = crate::serve::dispatch(&state, delete, &stop);
    assert!(response.get("error").is_none(), "{response}");
    let gc = crate::serve::Request {
        id: 4,
        method: "attachment_gc".to_owned(),
        params: json!({}),
    };
    let response = crate::serve::dispatch(&state, gc, &stop);
    let result = response
        .get("result")
        .cloned()
        .expect("attachment_gc result");
    assert_eq!(result["removed"], json!([]));
    assert_eq!(result["referenced"], json!([]));
    assert!(
        node.lock().unwrap().originals.contains_key(&id),
        "the node owns the original after the Content is deleted"
    );
}

fn request_hex(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

#[derive(Default)]
struct FakeAttachmentNodeState {
    contents: BTreeMap<String, Content>,
    originals: BTreeMap<String, Vec<u8>>,
    put_error: Option<RpcError>,
    get_error: Option<RpcError>,
    gc_error: Option<RpcError>,
    last_gc: Option<BTreeSet<String>>,
}

struct AttachmentNode {
    state: Arc<Mutex<FakeAttachmentNodeState>>,
}

impl AttachmentNode {
    fn new(state: Arc<Mutex<FakeAttachmentNodeState>>) -> Self {
        Self { state }
    }
}

impl crate::backend::NodeBackend for AttachmentNode {
    fn dir(&self) -> &Path {
        Path::new("/tmp/attachment-node")
    }

    fn save_body(
        &mut self,
        _id: &str,
        _body: &str,
        _expected_body: &str,
    ) -> RpcResult<NodeSavedOperation> {
        Err(RpcError::unsupported("attachment-node"))
    }

    fn save_edits(
        &mut self,
        _request_id: &str,
        _operations: &[crate::write::SaveOperation],
    ) -> RpcResult<Vec<NodeSavedOperation>> {
        Err(RpcError::unsupported("attachment-node"))
    }

    fn create_content(&mut self, _content: &Content) -> RpcResult<Content> {
        Err(RpcError::unsupported("attachment-node"))
    }

    fn delete_content(&mut self, id: &str, _expected_body: &str) -> RpcResult<()> {
        self.state
            .lock()
            .expect("fake node lock")
            .contents
            .remove(id);
        Ok(())
    }

    fn update_meta(
        &mut self,
        _id: &str,
        _expected_body: &str,
        _basis: &crate::backend::MetaBasis,
        _update: &crate::backend::MetaUpdate<'_>,
    ) -> RpcResult<NodeSavedOperation> {
        Err(RpcError::unsupported("attachment-node"))
    }

    fn search(&mut self, _query: &str) -> RpcResult<Vec<String>> {
        Err(RpcError::unsupported("attachment-node"))
    }

    fn fetch_content(&mut self, id: &str) -> RpcResult<Content> {
        self.state
            .lock()
            .expect("fake node lock")
            .contents
            .get(id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("node content {id:?} not found")))
    }

    fn attachment_put(
        &mut self,
        id: &str,
        prepared: &crate::store::PreparedAttachment,
        bytes: &[u8],
    ) -> RpcResult<Content> {
        let mut node = self.state.lock().expect("fake node lock");
        if let Some(error) = &node.put_error {
            return Err(error.clone());
        }
        let mut content = Content::fixture(id, "attachment", &prepared.name, String::new());
        content.kinds = vec!["wiki".to_owned(), "attachment".to_owned()];
        content.edit_token = request_hex(0x91);
        content.update_id = request_hex(0x90);
        content.body_update_id = Some(content.update_id.clone());
        content.attributes = vec![
            Attribute::new("attachment", "hash", json!(prepared.hash)),
            Attribute::new(
                "attachment",
                "binding",
                json!(crate::attachments::binding(id, bytes)),
            ),
            Attribute::new("attachment", "name", json!(prepared.name)),
            Attribute::new("attachment", "media_type", json!(prepared.media_type)),
            Attribute::new("attachment", "size", json!(bytes.len())),
        ];
        if let Some((width, height)) = prepared.dimensions {
            content
                .attributes
                .push(Attribute::new("attachment", "width", json!(width)));
            content
                .attributes
                .push(Attribute::new("attachment", "height", json!(height)));
        }
        node.originals.insert(id.to_owned(), bytes.to_vec());
        node.contents.insert(id.to_owned(), content.clone());
        Ok(content)
    }

    fn attachment_get(&mut self, id: &str) -> RpcResult<Vec<u8>> {
        let node = self.state.lock().expect("fake node lock");
        if let Some(error) = &node.get_error {
            return Err(error.clone());
        }
        node.originals.get(id).cloned().ok_or_else(|| {
            RpcError::not_found(format!(
                "attachment original for {id:?} not available on node"
            ))
        })
    }

    fn attachment_gc(&mut self, referenced: &BTreeSet<String>) -> RpcResult<Value> {
        let mut node = self.state.lock().expect("fake node lock");
        if let Some(error) = &node.gc_error {
            return Err(error.clone());
        }
        node.last_gc = Some(referenced.clone());
        Ok(json!({
            "removed": [],
            "kept": referenced.len(),
            "referenced": referenced.iter().cloned().collect::<Vec<_>>(),
        }))
    }

    fn write_unsupported(&self, method: &str) -> RpcError {
        RpcError::unsupported(method)
    }
}

#[test]
fn node_attachment_put_get_and_gc_round_trip() {
    let node = Arc::new(Mutex::new(FakeAttachmentNodeState::default()));
    let mut state = State::with_node_for_test(
        BTreeMap::new(),
        Box::new(AttachmentNode::new(Arc::clone(&node))),
    );
    let png = tiny_png(12, 5);
    let hash = crate::attachments::sha256_hex(&png);
    let created = state
        .attachment_put("photo.png", "image/png", &png, None, None)
        .unwrap();
    assert_eq!(created.content_type, "attachment");
    assert_eq!(created.title, "photo.png");
    assert!(created.kinds.iter().any(|kind| kind == "attachment"));
    assert_eq!(created.edit_token, request_hex(0x91));
    assert!(state.list().iter().any(|item| item.id == created.id));
    assert_eq!(
        node.lock().unwrap().originals.get(&created.id).unwrap(),
        &png
    );
    assert_eq!(state.attachment_get(&created.id).unwrap(), png);

    let report = state.attachment_gc().unwrap();
    assert_eq!(report["removed"], json!([]));
    let referenced = node
        .lock()
        .unwrap()
        .last_gc
        .clone()
        .expect("gc asked the node for the referenced set");
    assert!(referenced.contains(&hash));
}

#[test]
fn node_attachment_errors_transition_to_explicit_rpc_errors() {
    let node = Arc::new(Mutex::new(FakeAttachmentNodeState::default()));
    let mut state = State::with_node_for_test(
        BTreeMap::new(),
        Box::new(AttachmentNode::new(Arc::clone(&node))),
    );
    let png = tiny_png(3, 2);

    node.lock().unwrap().put_error = Some(RpcError::new(403, "write kind denied"));
    let error = state
        .attachment_put("denied.png", "image/png", &png, None, None)
        .unwrap_err();
    assert_eq!(error.code, 403);
    assert!(state.list().is_empty(), "a failed node put adds no Content");

    node.lock().unwrap().put_error = None;
    let created = state
        .attachment_put("photo.png", "image/png", &png, None, None)
        .unwrap();
    // A missing original is a 404; corrupt node bytes fail verification (500).
    node.lock().unwrap().get_error = Some(RpcError::not_found("not available on the node"));
    let error = state.attachment_get(&created.id).unwrap_err();
    assert_eq!(error.code, 404);
    assert!(error.message.contains("not available"), "{}", error.message);

    node.lock().unwrap().get_error = None;
    node.lock()
        .unwrap()
        .originals
        .insert(created.id.clone(), b"corrupt".to_vec());
    let error = state.attachment_get(&created.id).unwrap_err();
    assert_eq!(error.code, 500);
    assert!(
        error.message.contains("hash verification"),
        "{}",
        error.message
    );

    let error = state.attachment_get("missing").unwrap_err();
    assert_eq!(error.code, 404);

    node.lock().unwrap().gc_error = Some(RpcError::new(503, "node unreachable"));
    let error = state.attachment_gc().unwrap_err();
    assert_eq!(error.code, 503);
}

fn body_batch(state: &State, request_id: String, bodies: &[(&str, &str)]) -> BatchSaveRequest {
    BatchSaveRequest {
        request_id,
        operations: bodies
            .iter()
            .map(|(id, body)| {
                let current = state.open(id).unwrap();
                crate::write::SaveOperation {
                    id: (*id).to_owned(),
                    edit_token: current.edit_token,
                    body: (*body).to_owned(),
                }
            })
            .collect(),
    }
}

#[test]
fn batch_save_is_atomic_and_replays_its_receipt() {
    let mut state = sample_state();
    let second = state
        .create_page("Second", "second\n".to_owned(), vec![], vec![])
        .unwrap();
    let first_rev = state.open("p-test").unwrap().rev;
    let second_rev = state.open(&second.id).unwrap().rev;
    let request = body_batch(
        &state,
        request_hex(1),
        &[("p-test", "one\n"), (&second.id, "two\n")],
    );

    let first = state.save_batch(request.clone()).unwrap();
    assert_eq!(first.operations.len(), 2);
    assert!(
        first
            .operations
            .iter()
            .all(|operation| operation.status == SaveStatus::Saved)
    );
    assert_eq!(state.open("p-test").unwrap().rev, first_rev + 1);
    assert_eq!(state.open(&second.id).unwrap().rev, second_rev + 1);
    assert_eq!(state.open("p-test").unwrap().body, "one\n");
    assert_eq!(state.open(&second.id).unwrap().body, "two\n");
    assert_eq!(state.current_generation(), first.sequence);

    // The same request returns exactly the stored outcome and does not create
    // another revision or change position.
    let replay = state.save_batch(request.clone()).unwrap();
    assert_eq!(replay, first);
    assert_eq!(state.open("p-test").unwrap().rev, first_rev + 1);
    assert_eq!(state.open(&second.id).unwrap().rev, second_rev + 1);
    assert_eq!(state.current_generation(), first.sequence);

    let mut changed = request;
    changed.operations[0].body = "different\n".to_owned();
    let error = state.save_batch(changed).unwrap_err();
    assert_eq!(error.code, 409);
    assert_eq!(error.data.unwrap()["type"], "request_id_reuse");
}

#[test]
fn a_save_to_a_deleted_content_reports_a_deletion_conflict() {
    let mut state = sample_state();
    let old_token = state.open("p-test").unwrap().edit_token;
    state.delete("p-test").unwrap();

    let request = BatchSaveRequest {
        request_id: request_hex(8),
        operations: vec![crate::write::SaveOperation {
            id: "p-test".to_owned(),
            edit_token: old_token,
            body: "after delete\n".to_owned(),
        }],
    };
    let error = state.save_batch(request).unwrap_err();
    assert_eq!(error.code, 409);
    let data = error.data.expect("deletion conflict data");
    assert_eq!(data["type"], "deletion_conflict");
    assert_eq!(data["deletion_conflict"], true);
    assert_eq!(data["id"], "p-test");

    let error = state.save("p-test", 1, "legacy\n".to_owned()).unwrap_err();
    assert_eq!(error.code, 409);
    assert_eq!(error.data.unwrap()["type"], "deletion_conflict");
}

#[test]
fn a_stale_token_in_a_batch_rejects_every_operation() {
    let mut state = sample_state();
    let second = state
        .create_page("Second", "second\n".to_owned(), vec![], vec![])
        .unwrap();
    let first_before = state.open("p-test").unwrap();
    let second_before = state.open(&second.id).unwrap();
    let before_sequence = state.current_generation();
    let mut request = body_batch(
        &state,
        request_hex(2),
        &[("p-test", "one\n"), (&second.id, "two\n")],
    );
    request.operations[1].edit_token = request_hex(99);

    let error = state.save_batch(request).unwrap_err();
    assert_eq!(error.code, 409);
    assert_eq!(error.data.unwrap()["type"], "revision_conflict");
    let first_after = state.open("p-test").unwrap();
    let second_after = state.open(&second.id).unwrap();
    assert_eq!(first_after.body, first_before.body);
    assert_eq!(first_after.rev, first_before.rev);
    assert_eq!(first_after.edit_token, first_before.edit_token);
    assert_eq!(second_after.body, second_before.body);
    assert_eq!(second_after.rev, second_before.rev);
    assert_eq!(state.current_generation(), before_sequence);
}

#[test]
fn legacy_rev_save_still_works_and_rotates_the_token() {
    let mut state = sample_state();
    let before = state.open("p-test").unwrap();
    let saved = state
        .save("p-test", before.rev, "legacy\n".to_owned())
        .unwrap();
    assert_eq!(saved.body, "legacy\n");
    assert_ne!(saved.edit_token, before.edit_token);
    assert!(!saved.update_id.is_empty());
    assert!(saved.body_update_id.is_some());
    let mut request = body_batch(&state, request_hex(4), &[("p-test", "new\n")]);
    request.operations[0].edit_token = before.edit_token;
    let error = state.save_batch(request).unwrap_err();
    assert_eq!(error.code, 409);
    assert_eq!(state.open("p-test").unwrap().body, "legacy\n");
}

struct StubNode {
    saved: Vec<NodeSavedOperation>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    last_request: Option<(String, Vec<crate::write::SaveOperation>)>,
}

impl StubNode {
    fn new(saved: Vec<NodeSavedOperation>, calls: Arc<std::sync::atomic::AtomicUsize>) -> Self {
        Self {
            saved,
            calls,
            last_request: None,
        }
    }
}

impl crate::backend::NodeBackend for StubNode {
    fn dir(&self) -> &Path {
        Path::new("/tmp/stub-node")
    }

    fn save_body(
        &mut self,
        _id: &str,
        _body: &str,
        _expected_body: &str,
    ) -> RpcResult<NodeSavedOperation> {
        Err(RpcError::unsupported("stub"))
    }

    fn save_edits(
        &mut self,
        request_id: &str,
        operations: &[crate::write::SaveOperation],
    ) -> RpcResult<Vec<NodeSavedOperation>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.last_request = Some((request_id.to_owned(), operations.to_vec()));
        Ok(std::mem::take(&mut self.saved))
    }

    fn create_content(&mut self, _content: &Content) -> RpcResult<Content> {
        Err(RpcError::unsupported("stub"))
    }

    fn delete_content(&mut self, _id: &str, _expected_body: &str) -> RpcResult<()> {
        Err(RpcError::unsupported("stub"))
    }

    fn update_meta(
        &mut self,
        _id: &str,
        _expected_body: &str,
        _basis: &crate::backend::MetaBasis,
        _update: &crate::backend::MetaUpdate<'_>,
    ) -> RpcResult<NodeSavedOperation> {
        Err(RpcError::unsupported("stub"))
    }

    fn search(&mut self, _query: &str) -> RpcResult<Vec<String>> {
        Err(RpcError::unsupported("stub"))
    }

    fn fetch_content(&mut self, _id: &str) -> RpcResult<Content> {
        Err(RpcError::unsupported("stub"))
    }

    fn write_unsupported(&self, method: &str) -> RpcError {
        RpcError::unsupported(method)
    }
}

fn node_state(saved: Vec<NodeSavedOperation>) -> (State, Arc<std::sync::atomic::AtomicUsize>) {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let page = Content::fixture("p-test", "page", "Test", "before\n".to_owned());
    let mut state = State::from_contents([(page.id.clone(), page)].into_iter().collect());
    state.backend = Backend::Node(Arc::new(Mutex::new(
        Box::new(StubNode::new(saved, calls.clone())) as Box<dyn NodeBackend>,
    )));
    (state, calls)
}

#[test]
fn node_batch_keeps_conflict_outcome_and_metadata() {
    let conflict = json!({"type": "body"});
    let mut view = Content::fixture("p-test", "page", "Test", "other writer\n".to_owned());
    view.edit_token = request_hex(20);
    view.body_update_id = Some(request_hex(21));
    let update_id = request_hex(22);
    let (mut state, calls) = node_state(vec![NodeSavedOperation {
        update_id: update_id.clone(),
        edit_token: request_hex(20),
        body_update_id: Some(request_hex(21)),
        conflicts: vec![conflict.clone()],
        conflicts_omitted: false,
        deletion_conflict: false,
        updated_at: 77,
        view: Some(view),
    }]);
    let request = body_batch(&state, request_hex(5), &[("p-test", "mine\n")]);

    let receipt = state.save_batch(request.clone()).unwrap();
    assert_eq!(receipt.operations[0].status, SaveStatus::Conflicted);
    assert_eq!(receipt.operations[0].update_id, update_id);
    assert_eq!(
        receipt.operations[0].body_update_id.as_deref(),
        Some(request_hex(21).as_str())
    );
    assert_eq!(receipt.operations[0].edit_token, request_hex(20));
    assert_eq!(receipt.operations[0].conflicts, vec![conflict]);
    assert_eq!(receipt.operations[0].updated_at, 77);
    assert!(
        receipt.operations[0].stored_body.is_none(),
        "a conflicted operation does not claim a stored body"
    );
    // The node's selected body is installed, not this write's rejected body.
    assert_eq!(state.open("p-test").unwrap().body, "other writer\n");
    assert_eq!(
        state.conflicts("p-test").unwrap()["type"],
        "revision_conflict",
        "the conflicted batch operation keeps a conflict record"
    );

    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let replay = state.save_batch(request).unwrap();
    assert_eq!(replay, receipt);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn node_view_omitted_success_keeps_the_next_token_and_falls_back_to_update_id() {
    let update_id = request_hex(31);
    let token = request_hex(32);
    let (mut state, _calls) = node_state(vec![NodeSavedOperation {
        update_id: update_id.clone(),
        edit_token: token.clone(),
        body_update_id: Some(update_id.clone()),
        conflicts: Vec::new(),
        conflicts_omitted: false,
        deletion_conflict: false,
        updated_at: 88,
        view: None,
    }]);
    let request = body_batch(&state, request_hex(6), &[("p-test", "mine\n")]);
    let receipt = state.save_batch(request).unwrap();
    assert_eq!(receipt.operations[0].status, SaveStatus::Saved);
    assert_eq!(
        receipt.operations[0].body_update_id.as_deref(),
        Some(update_id.as_str())
    );
    assert_eq!(receipt.operations[0].edit_token, token);
    assert_eq!(receipt.operations[0].updated_at, 88);
    assert_eq!(receipt.operations[0].stored_body.as_deref(), Some("mine\n"));
    let content = state.open("p-test").unwrap();
    assert_eq!(content.body, "mine\n");
    assert_eq!(content.edit_token, token);
}

#[test]
fn node_batch_receipt_carries_the_installed_stored_body() {
    let mut view = Content::fixture("p-test", "page", "Test", "server stored\n".to_owned());
    view.edit_token = request_hex(0x20);
    view.body_update_id = Some(request_hex(0x21));
    let (mut state, _calls) = node_state(vec![NodeSavedOperation {
        update_id: request_hex(0x22),
        edit_token: request_hex(0x20),
        body_update_id: Some(request_hex(0x21)),
        conflicts: Vec::new(),
        conflicts_omitted: false,
        deletion_conflict: false,
        updated_at: 55,
        view: Some(view),
    }]);
    let request = body_batch(&state, request_hex(7), &[("p-test", "mine\n")]);
    let receipt = state.save_batch(request.clone()).unwrap();
    assert_eq!(receipt.operations[0].status, SaveStatus::Saved);
    assert_eq!(
        receipt.operations[0].stored_body.as_deref(),
        Some("server stored\n"),
        "stored_body is the installed view body, not the request body"
    );
    assert_eq!(state.open("p-test").unwrap().body, "server stored\n");
    let replay = state.save_batch(request).unwrap();
    assert_eq!(replay, receipt);
}

#[test]
fn save_receipts_serialize_the_stored_body_for_save_and_save_batch() {
    let state = Arc::new(Mutex::new(sample_state()));
    let stop = std::sync::atomic::AtomicBool::new(false);
    let token = state.lock().unwrap().open("p-test").unwrap().edit_token;
    let single = crate::serve::dispatch(
        &state,
        crate::serve::Request {
            id: 1,
            method: "save".to_owned(),
            params: json!({
                "request_id": request_hex(0x41),
                "id": "p-test",
                "edit_token": token,
                "body": "stored without newline",
            }),
        },
        &stop,
    );
    assert!(single.get("error").is_none(), "{single}");
    assert_eq!(
        single["result"]["operations"][0]["stored_body"],
        "stored without newline\n"
    );
    let replay = crate::serve::dispatch(
        &state,
        crate::serve::Request {
            id: 2,
            method: "save".to_owned(),
            params: json!({
                "request_id": request_hex(0x41),
                "id": "p-test",
                "edit_token": token,
                "body": "stored without newline",
            }),
        },
        &stop,
    );
    assert_eq!(replay["result"], single["result"]);

    let token = state.lock().unwrap().open("p-test").unwrap().edit_token;
    let batch = crate::serve::dispatch(
        &state,
        crate::serve::Request {
            id: 3,
            method: "save_batch".to_owned(),
            params: json!({
                "request_id": request_hex(0x42),
                "operations": [{
                    "id": "p-test",
                    "edit_token": token,
                    "body": "batch body",
                }],
            }),
        },
        &stop,
    );
    assert!(batch.get("error").is_none(), "{batch}");
    assert_eq!(
        batch["result"]["operations"][0]["stored_body"],
        "batch body\n"
    );
}

#[derive(Clone, Debug)]
struct RecordedMetaUpdate {
    basis: crate::backend::MetaBasis,
    title: Option<String>,
    tags: Option<Vec<String>>,
    aliases: Option<Vec<String>>,
    attributes: Option<Vec<Attribute>>,
}

struct RemoteNodeState {
    content: Content,
    next: u64,
    update_meta_calls: usize,
    save_body_calls: usize,
    create_calls: usize,
    recorded: Option<RecordedMetaUpdate>,
    fail_update: Option<RpcError>,
    save_body_conflict: bool,
}

impl RemoteNodeState {
    fn new(content: Content) -> Self {
        Self {
            content,
            next: 0,
            update_meta_calls: 0,
            save_body_calls: 0,
            create_calls: 0,
            recorded: None,
            fail_update: None,
            save_body_conflict: false,
        }
    }

    fn mint(&mut self, body_changed: bool) -> (String, String) {
        self.next += 1;
        let update_id = request_hex(0x40 + self.next as u8);
        let edit_token = request_hex(0x50 + self.next as u8);
        self.content.update_id = update_id.clone();
        self.content.edit_token = edit_token.clone();
        if body_changed {
            self.content.body_update_id = Some(update_id.clone());
        }
        self.content.updated_at = 500 + self.next as i64;
        (update_id, edit_token)
    }

    fn saved(
        &self,
        update_id: String,
        edit_token: String,
        view: Option<Content>,
    ) -> NodeSavedOperation {
        NodeSavedOperation {
            update_id,
            edit_token,
            body_update_id: self.content.body_update_id.clone(),
            conflicts: Vec::new(),
            conflicts_omitted: false,
            deletion_conflict: false,
            updated_at: self.content.updated_at,
            view,
        }
    }
}

struct RemoteNode {
    state: Arc<Mutex<RemoteNodeState>>,
}

impl RemoteNode {
    fn new(content: Content) -> (Self, Arc<Mutex<RemoteNodeState>>) {
        let state = Arc::new(Mutex::new(RemoteNodeState::new(content)));
        (
            Self {
                state: Arc::clone(&state),
            },
            state,
        )
    }
}

impl crate::backend::NodeBackend for RemoteNode {
    fn dir(&self) -> &Path {
        Path::new("/tmp/remote-node")
    }

    fn save_body(
        &mut self,
        id: &str,
        body: &str,
        expected_body: &str,
    ) -> RpcResult<NodeSavedOperation> {
        let mut node = self.state.lock().expect("remote node lock");
        node.save_body_calls += 1;
        if node.content.id != id || node.content.body != expected_body {
            return Err(RpcError::conflict("node body changed"));
        }
        if node.save_body_conflict {
            let mut view = node.content.clone();
            view.body = "selected remote body\n".to_owned();
            view.edit_token = request_hex(0x77);
            view.update_id = request_hex(0x78);
            view.body_update_id = Some(request_hex(0x79));
            view.updated_at = 900;
            return Ok(NodeSavedOperation {
                update_id: request_hex(0x78),
                edit_token: request_hex(0x77),
                body_update_id: Some(request_hex(0x79)),
                conflicts: vec![json!({"type": "body"})],
                conflicts_omitted: false,
                deletion_conflict: false,
                updated_at: 900,
                view: Some(view),
            });
        }
        node.content.body = body.to_owned();
        let (update_id, edit_token) = node.mint(true);
        let view = node.content.clone();
        Ok(node.saved(update_id, edit_token, Some(view)))
    }

    fn save_edits(
        &mut self,
        _request_id: &str,
        _operations: &[crate::write::SaveOperation],
    ) -> RpcResult<Vec<NodeSavedOperation>> {
        Err(RpcError::unsupported("remote-node"))
    }

    fn create_content(&mut self, content: &Content) -> RpcResult<Content> {
        let mut node = self.state.lock().expect("remote node lock");
        node.create_calls += 1;
        node.next += 1;
        let mut created = content.clone();
        created.update_id = request_hex(0x60 + node.next as u8);
        created.edit_token = request_hex(0x70 + node.next as u8);
        created.body_update_id = Some(created.update_id.clone());
        Ok(created)
    }

    fn delete_content(&mut self, _id: &str, _expected_body: &str) -> RpcResult<()> {
        Err(RpcError::unsupported("remote-node"))
    }

    fn update_meta(
        &mut self,
        id: &str,
        expected_body: &str,
        basis: &crate::backend::MetaBasis,
        update: &crate::backend::MetaUpdate<'_>,
    ) -> RpcResult<NodeSavedOperation> {
        let mut node = self.state.lock().expect("remote node lock");
        node.update_meta_calls += 1;
        node.recorded = Some(RecordedMetaUpdate {
            basis: basis.clone(),
            title: update.title.map(str::to_owned),
            tags: update.tags.map(|tags| tags.to_vec()),
            aliases: update.aliases.map(|aliases| aliases.to_vec()),
            attributes: update.attributes.map(|attributes| attributes.to_vec()),
        });
        if let Some(error) = &node.fail_update {
            return Err(error.clone());
        }
        if node.content.id != id || node.content.body != expected_body {
            return Err(RpcError::conflict("node content changed"));
        }
        let fields = crate::backend::meta_conflict_fields(
            basis,
            &node.content,
            update.title,
            update.tags,
            update.aliases,
            update.attributes,
        );
        if !fields.is_empty() {
            return Err(crate::backend::meta_conflict_error(id, fields));
        }
        if let Some(title) = update.title {
            node.content.title = title.to_owned();
        }
        if let Some(tags) = update.tags {
            node.content.tags = tags.to_vec();
        }
        if let Some(aliases) = update.aliases {
            node.content.aliases = aliases.to_vec();
        }
        if let Some(attributes) = update.attributes {
            node.content.attributes = attributes.to_vec();
        }
        let (update_id, edit_token) = node.mint(false);
        let view = node.content.clone();
        Ok(node.saved(update_id, edit_token, Some(view)))
    }

    fn search(&mut self, _query: &str) -> RpcResult<Vec<String>> {
        Err(RpcError::unsupported("remote-node"))
    }

    fn fetch_content(&mut self, id: &str) -> RpcResult<Content> {
        let node = self.state.lock().expect("remote node lock");
        if node.content.id == id {
            Ok(node.content.clone())
        } else {
            Err(RpcError::not_found("node content not found"))
        }
    }

    fn write_unsupported(&self, method: &str) -> RpcError {
        RpcError::unsupported(method)
    }
}

fn remote_node_state(local: Content, remote: Content) -> (State, Arc<Mutex<RemoteNodeState>>) {
    let (node, node_state) = RemoteNode::new(remote);
    let state = State::with_node_for_test(
        [(local.id.clone(), local)].into_iter().collect(),
        Box::new(node),
    );
    (state, node_state)
}

fn meta_fixture() -> Content {
    let mut content = Content::fixture("p-meta", "page", "Local", "body\n".to_owned());
    content.tags = vec!["local".to_owned()];
    content.aliases = vec!["local-alias".to_owned()];
    content.attributes = vec![Attribute::new("user", "status", json!("draft"))];
    content.edit_token = request_hex(0x01);
    content.update_id = request_hex(0x02);
    content.body_update_id = Some(request_hex(0x02));
    content
}

#[test]
fn node_update_meta_conflicts_when_another_device_changed_metadata() {
    let local = meta_fixture();
    let mut remote = local.clone();
    remote.title = "Remote".to_owned();
    remote.tags = vec!["remote".to_owned()];
    remote.aliases = vec!["remote-alias".to_owned()];
    remote.edit_token = request_hex(0x03);
    let (mut state, node) = remote_node_state(local.clone(), remote.clone());
    let error = state
        .update_meta(
            "p-meta",
            Some(local.rev),
            Some("Local New".to_owned()),
            Some(vec!["local-new".to_owned()]),
            Some(vec!["local-new-alias".to_owned()]),
        )
        .unwrap_err();
    assert_eq!(error.code, 409);
    let data = error.data.expect("conflict data");
    assert_eq!(data["type"], "revision_conflict");
    let fields = data["fields"].as_array().unwrap();
    for field in ["title", "tags", "aliases"] {
        assert!(
            fields.iter().any(|entry| entry["field"]["type"] == field),
            "missing {field} conflict field: {data}"
        );
    }
    let node = node.lock().unwrap();
    assert_eq!(
        node.content, remote,
        "the remote metadata is not overwritten"
    );
    assert_eq!(node.update_meta_calls, 1);
    drop(node);
    let after = state.open("p-meta").unwrap();
    assert_eq!(after.title, local.title);
    assert_eq!(after.tags, local.tags);
    assert_eq!(after.aliases, local.aliases);
    assert_eq!(after.rev, local.rev);
    assert_eq!(after.edit_token, local.edit_token);
}

#[test]
fn node_update_meta_with_attributes_conflicts_when_another_device_changed_attributes() {
    let local = meta_fixture();
    let mut remote = local.clone();
    remote.attributes = vec![Attribute::new("user", "status", json!("done"))];
    remote.edit_token = request_hex(0x04);
    let (mut state, node) = remote_node_state(local.clone(), remote.clone());
    let error = state
        .update_meta_with_attributes(
            "p-meta",
            Some(local.rev),
            None,
            None,
            None,
            Some(vec![Attribute::new("user", "status", json!("final"))]),
        )
        .unwrap_err();
    assert_eq!(error.code, 409);
    let data = error.data.expect("conflict data");
    assert_eq!(data["type"], "revision_conflict");
    assert!(
        data["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["field"]["type"] == "attributes"),
        "{data}"
    );
    let node = node.lock().unwrap();
    assert_eq!(node.content.attributes, remote.attributes);
    assert_eq!(node.update_meta_calls, 1);
    drop(node);
    let after = state.open("p-meta").unwrap();
    assert_eq!(after.attributes, local.attributes);
    assert_eq!(after.rev, local.rev);
}

#[test]
fn node_update_meta_with_attributes_uses_one_combined_node_edit() {
    let local = meta_fixture();
    let (mut state, node) = remote_node_state(local.clone(), local.clone());
    let updated = state
        .update_meta_with_attributes(
            "p-meta",
            Some(local.rev),
            Some("New".to_owned()),
            Some(vec!["new".to_owned()]),
            Some(vec!["new-alias".to_owned()]),
            Some(vec![
                Attribute::new("user", "status", json!("done")),
                Attribute::new("user", "due", json!("tomorrow")),
            ]),
        )
        .unwrap();
    assert_eq!(updated.title, "New");
    assert_eq!(updated.tags, ["new"]);
    assert_eq!(updated.aliases, ["new-alias"]);
    assert_eq!(updated.attributes.len(), 2);
    assert_eq!(updated.rev, local.rev + 1);
    let node = node.lock().unwrap();
    assert_eq!(
        node.update_meta_calls, 1,
        "metadata and attributes must use one node Edit"
    );
    let recorded = node.recorded.as_ref().expect("recorded update");
    assert_eq!(recorded.basis.title, "Local");
    assert_eq!(recorded.basis.tags, ["local"]);
    assert_eq!(recorded.basis.aliases, ["local-alias"]);
    assert_eq!(
        recorded.basis.attributes,
        vec![Attribute::new("user", "status", json!("draft"))]
    );
    assert_eq!(recorded.title.as_deref(), Some("New"));
    assert_eq!(recorded.tags.as_deref(), Some(&["new".to_owned()][..]));
    assert_eq!(
        recorded.aliases.as_deref(),
        Some(&["new-alias".to_owned()][..])
    );
    assert_eq!(recorded.attributes.as_ref().unwrap().len(), 2);
    assert_eq!(node.content.title, "New");
    assert_eq!(node.content.attributes.len(), 2);
    drop(node);
    let after = state.open("p-meta").unwrap();
    assert_eq!(after.title, "New");
    assert_eq!(after.tags, ["new"]);
    assert_eq!(after.aliases, ["new-alias"]);
    assert_eq!(after.attributes, updated.attributes);
}

#[test]
fn failed_combined_node_edit_leaves_local_metadata_unchanged() {
    let local = meta_fixture();
    let remote = local.clone();
    let (mut state, node) = remote_node_state(local.clone(), remote.clone());
    node.lock().unwrap().fail_update = Some(RpcError::new(503, "node unavailable"));
    let before = state.open("p-meta").unwrap();
    let error = state
        .update_meta_with_attributes(
            "p-meta",
            Some(local.rev),
            Some("New".to_owned()),
            Some(vec!["new".to_owned()]),
            Some(vec!["new-alias".to_owned()]),
            Some(vec![Attribute::new("user", "status", json!("done"))]),
        )
        .unwrap_err();
    assert_eq!(error.code, 503);
    let after = state.open("p-meta").unwrap();
    assert_eq!(after.title, before.title);
    assert_eq!(after.tags, before.tags);
    assert_eq!(after.aliases, before.aliases);
    assert_eq!(after.attributes, before.attributes);
    assert_eq!(after.rev, before.rev);
    assert_eq!(after.edit_token, before.edit_token);
    assert_eq!(after.update_id, before.update_id);
    assert_eq!(after.body_update_id, before.body_update_id);
    assert_eq!(after.body, before.body);
    let node = node.lock().unwrap();
    assert_eq!(node.update_meta_calls, 1);
    assert_eq!(
        node.content, remote,
        "the failed edit does not reach the node"
    );
}

#[test]
fn legacy_node_save_surfaces_a_conflicted_receipt_as_409() {
    let mut local = Content::fixture("p-test", "page", "Test", "local\n".to_owned());
    local.edit_token = request_hex(0x01);
    local.update_id = request_hex(0x02);
    local.body_update_id = Some(request_hex(0x02));
    let remote = local.clone();
    let (mut state, node) = remote_node_state(local.clone(), remote);
    node.lock().unwrap().save_body_conflict = true;
    let error = state
        .save("p-test", local.rev, "mine\n".to_owned())
        .unwrap_err();
    assert_eq!(error.code, 409);
    let data = error.data.expect("conflict data");
    assert_eq!(data["type"], "revision_conflict");
    assert_eq!(data["conflicts"][0]["type"], "body");
    assert!(
        data["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["field"]["type"] == "body"),
        "{data}"
    );
    let after = state.open("p-test").unwrap();
    assert_eq!(after.body, "local\n");
    assert_eq!(after.rev, local.rev);
    assert_eq!(after.edit_token, local.edit_token);
    assert_eq!(
        state.conflicts("p-test").unwrap()["type"],
        "revision_conflict"
    );
    assert_eq!(node.lock().unwrap().save_body_calls, 1);
}

#[test]
fn convert_fence_surfaces_a_conflicted_page_receipt_as_409() {
    let mut page = Content::fixture(
        "p-host",
        "page",
        "Host",
        "!```ledger\n2026-11-16 * x\n```\n".to_owned(),
    );
    page.updated_at = 1;
    page.edit_token = request_hex(0x01);
    page.update_id = request_hex(0x02);
    page.body_update_id = Some(request_hex(0x02));
    let remote = page.clone();
    let (mut state, node) = remote_node_state(page.clone(), remote);
    node.lock().unwrap().save_body_conflict = true;
    let error = state
        .convert_fence("p-host", FenceSelection::Index(0), None)
        .unwrap_err();
    assert_eq!(error.code, 409);
    let data = error.data.expect("partial conversion data");
    assert_eq!(data["type"], "partial_conversion");
    assert_eq!(data["conflicts"][0]["type"], "body");
    assert!(
        data["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["field"]["type"] == "body"),
        "{data}"
    );
    let after = state.open("p-host").unwrap();
    assert_eq!(after.body, page.body);
    assert_eq!(after.rev, page.rev);
    assert_eq!(after.edit_token, page.edit_token);
    let snippet_id = data["snippet_id"].as_str().unwrap().to_owned();
    assert!(
        state.open(&snippet_id).is_ok(),
        "the snippet created before the page conflict stays visible"
    );
    let node = node.lock().unwrap();
    assert_eq!(node.create_calls, 1);
    assert_eq!(node.save_body_calls, 1);
}

fn settings_attribute(namespace: &str, key: &str, value: &str) -> Attribute {
    Attribute {
        namespace: namespace.to_owned(),
        key: key.to_owned(),
        value: json!(value),
        extra: BTreeMap::new(),
    }
}

fn settings_content(id: &str, updated_at: i64, attributes: Vec<Attribute>) -> Content {
    let mut content = Content::fixture(id, "page", "Harmion Settings", "\n".to_owned());
    content.kinds = vec![HARMION_SETTINGS_KIND.to_owned()];
    content.updated_at = updated_at;
    content.attributes = attributes;
    content
}

fn attribute_value<'a>(content: &'a Content, namespace: &str, key: &str) -> Option<&'a Value> {
    content
        .attributes
        .iter()
        .find(|attribute| attribute.namespace == namespace && attribute.key == key)
        .map(|attribute| &attribute.value)
}

struct SettingsNode {
    contents: Vec<Content>,
    conflicts_left: usize,
    update_calls: Arc<std::sync::atomic::AtomicUsize>,
    load_calls: Arc<std::sync::atomic::AtomicUsize>,
}

impl SettingsNode {
    fn head_index(&self) -> Option<usize> {
        self.contents
            .iter()
            .enumerate()
            .min_by(|(_, left), (_, right)| {
                right
                    .updated_at
                    .cmp(&left.updated_at)
                    .then_with(|| left.id.cmp(&right.id))
            })
            .map(|(index, _)| index)
    }
}

impl NodeBackend for SettingsNode {
    fn dir(&self) -> &Path {
        Path::new("/tmp/settings-node")
    }

    fn save_body(
        &mut self,
        _id: &str,
        _body: &str,
        _expected_body: &str,
    ) -> RpcResult<NodeSavedOperation> {
        Err(RpcError::unsupported("settings-node"))
    }

    fn save_edits(
        &mut self,
        _request_id: &str,
        _operations: &[crate::write::SaveOperation],
    ) -> RpcResult<Vec<NodeSavedOperation>> {
        Err(RpcError::unsupported("settings-node"))
    }

    fn create_content(&mut self, content: &Content) -> RpcResult<Content> {
        let mut created = content.clone();
        created.edit_token = request_hex(0x91);
        self.contents.push(created.clone());
        Ok(created)
    }

    fn delete_content(&mut self, _id: &str, _expected_body: &str) -> RpcResult<()> {
        Err(RpcError::unsupported("settings-node"))
    }

    fn update_meta(
        &mut self,
        id: &str,
        expected_body: &str,
        _basis: &crate::backend::MetaBasis,
        update: &crate::backend::MetaUpdate<'_>,
    ) -> RpcResult<NodeSavedOperation> {
        self.update_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.conflicts_left > 0 {
            self.conflicts_left -= 1;
            // Another device writes between our read and our update. The
            // retry must reload the new head and keep its unrelated key.
            if let Some(index) = self.head_index() {
                let head = &mut self.contents[index];
                head.updated_at = head.updated_at.saturating_add(250);
                head.attributes.retain(|attribute| {
                    !(attribute.namespace == "folio" && attribute.key == "home-sort")
                });
                head.attributes
                    .push(settings_attribute("folio", "home-sort", "orphan"));
            }
            return Err(RpcError::conflict("revision conflict")
                .with_data(json!({"type": "revision_conflict", "id": id})));
        }
        let content = self
            .contents
            .iter_mut()
            .find(|content| content.id == id)
            .ok_or_else(|| RpcError::not_found(format!("content {id:?} not found")))?;
        if content.body != expected_body {
            return Err(RpcError::conflict("body changed"));
        }
        if let Some(attributes) = update.attributes {
            content.attributes = attributes.to_vec();
        }
        content.rev = content.rev.saturating_add(1);
        content.updated_at = content.updated_at.saturating_add(1);
        content.edit_token = request_hex(0x92);
        content.update_id = request_hex(0x93);
        let view = content.clone();
        Ok(NodeSavedOperation {
            update_id: view.update_id.clone(),
            edit_token: view.edit_token.clone(),
            body_update_id: view.body_update_id.clone(),
            conflicts: Vec::new(),
            conflicts_omitted: false,
            deletion_conflict: false,
            updated_at: view.updated_at,
            view: Some(view),
        })
    }

    fn search(&mut self, _query: &str) -> RpcResult<Vec<String>> {
        Err(RpcError::unsupported("settings-node"))
    }

    fn fetch_content(&mut self, id: &str) -> RpcResult<Content> {
        self.contents
            .iter()
            .find(|content| content.id == id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("content {id:?} not found")))
    }

    fn load_settings(&mut self) -> RpcResult<Vec<Content>> {
        self.load_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self.contents.clone())
    }

    fn write_unsupported(&self, method: &str) -> RpcError {
        RpcError::unsupported(method)
    }
}

#[test]
fn settings_resolve_key_wise_by_updated_at_desc_then_id_asc() {
    // `s-a` and `s-b` share the newest timestamp; `s-a` wins by Content ID.
    let higher_a = settings_content(
        "s-a",
        200,
        vec![
            settings_attribute("harmion", "timezone", "UTC"),
            settings_attribute("folio", "daily-template", ""),
            settings_attribute("folio", "home-sort", "linked"),
        ],
    );
    let higher_b = settings_content(
        "s-b",
        200,
        vec![
            settings_attribute("harmion", "timezone", "Asia/Tokyo"),
            settings_attribute("harmion", "day-start", "04:30"),
            settings_attribute("folio", "daily-template", "daily-tpl"),
        ],
    );
    let older = settings_content(
        "s-old",
        100,
        vec![
            settings_attribute("harmion", "timezone", "America/Los_Angeles"),
            settings_attribute("harmion", "day-start", "12:00"),
            settings_attribute("folio", "new-page-template", "page-tpl"),
        ],
    );
    let mut mixed = Content::fixture("s-mixed", "page", "Legacy", "\n".to_owned());
    mixed.kinds = vec!["wiki".to_owned(), HARMION_SETTINGS_KIND.to_owned()];
    mixed.updated_at = 999;
    mixed.attributes = vec![settings_attribute("harmion", "timezone", "Europe/Paris")];
    let mut state = State::from_contents(
        [
            (higher_a.id.clone(), higher_a),
            (higher_b.id.clone(), higher_b),
            (older.id.clone(), older),
            (mixed.id.clone(), mixed),
        ]
        .into_iter()
        .collect(),
    );
    let resolved = state.resolved_settings().unwrap();
    assert_eq!(resolved.timezone.as_deref(), Some("UTC"));
    assert_eq!(resolved.day_start, parse_day_start("04:30"));
    assert_eq!(resolved.folio_daily_template.as_deref(), Some("daily-tpl"));
    assert_eq!(
        resolved.folio_new_page_template.as_deref(),
        Some("page-tpl")
    );
    assert_eq!(resolved.folio_home_sort.as_deref(), Some("linked"));
}

#[test]
fn settings_create_and_update_use_only_harmion_settings_kind_and_changed_keys() {
    let mut state = sample_state();
    let (created, resolved) = state
        .update_settings(&[
            (HARMION_TIMEZONE.to_owned(), Some("Asia/Tokyo".to_owned())),
            (HARMION_DAY_START.to_owned(), Some("05:15".to_owned())),
            (
                FOLIO_DAILY_TEMPLATE.to_owned(),
                Some("daily-tpl".to_owned()),
            ),
        ])
        .unwrap();
    assert_eq!(created.kinds, [HARMION_SETTINGS_KIND]);
    assert_eq!(resolved.timezone.as_deref(), Some("Asia/Tokyo"));
    assert_eq!(resolved.day_start, parse_day_start("05:15"));
    assert_eq!(resolved.folio_daily_template.as_deref(), Some("daily-tpl"));
    assert!(
        state.list().iter().all(|summary| summary.id != created.id),
        "settings Content must not appear in the wiki list"
    );

    let (updated, resolved) = state
        .update_settings(&[(HARMION_TIMEZONE.to_owned(), None)])
        .unwrap();
    assert_eq!(updated.id, created.id);
    assert_eq!(resolved.timezone, None);
    assert_eq!(resolved.day_start, parse_day_start("05:15"));
    assert_eq!(resolved.folio_daily_template.as_deref(), Some("daily-tpl"));
    assert_eq!(
        attribute_value(&updated, "harmion", "timezone"),
        None,
        "only the requested key is removed"
    );
    assert!(
        state.list().iter().all(|summary| summary.id != created.id),
        "an update must not add settings to the list"
    );

    for (key, value) in [
        (HARMION_TIMEZONE, "Not/AZone"),
        (HARMION_DAY_START, "12:00"),
        ("user.daily-template", "legacy"),
    ] {
        let error = state
            .update_settings(&[(key.to_owned(), Some(value.to_owned()))])
            .unwrap_err();
        assert_eq!(error.code, 400, "{key}={value}");
    }
}

#[test]
fn settings_stay_out_of_transclusion_and_link_resolution() {
    let settings = settings_content(
        "s-settings",
        200,
        vec![settings_attribute("harmion", "timezone", "Asia/Tokyo")],
    );
    let mut page = Content::fixture(
        "p-link",
        "page",
        "Linker",
        "![[Harmion Settings]]\n".to_owned(),
    );
    page.updated_at = 100;
    let state = State::from_contents(
        [(settings.id.clone(), settings), (page.id.clone(), page)]
            .into_iter()
            .collect(),
    );

    let listed = state.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "p-link");
    let response = state.transclude("p-link", 1).unwrap();
    assert!(response.children.iter().all(|child| {
        child.id.as_deref() != Some("s-settings") && !child.resolved && child.id.is_none()
    }));
    assert!(
        response
            .body
            .contains("transclude missing: Harmion Settings")
    );
}

#[test]
fn settings_update_reloads_after_409_and_reapplies_only_requested_keys() {
    let head = settings_content(
        "s-head",
        200,
        vec![
            settings_attribute("harmion", "timezone", "UTC"),
            settings_attribute("folio", "daily-template", "old-daily"),
        ],
    );
    let lower = settings_content(
        "s-lower",
        100,
        vec![
            settings_attribute("harmion", "day-start", "01:00"),
            settings_attribute("folio", "home-sort", "linked"),
        ],
    );
    let update_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let load_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let node = SettingsNode {
        contents: vec![head, lower],
        conflicts_left: 1,
        update_calls: Arc::clone(&update_calls),
        load_calls: Arc::clone(&load_calls),
    };
    let mut state = State::with_node_for_test(BTreeMap::new(), Box::new(node));

    let (updated, resolved) = state
        .update_settings(&[(HARMION_DAY_START.to_owned(), Some("04:30".to_owned()))])
        .unwrap();
    assert_eq!(updated.id, "s-head");
    assert_eq!(update_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(load_calls.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    assert_eq!(resolved.timezone.as_deref(), Some("UTC"));
    assert_eq!(resolved.day_start, parse_day_start("04:30"));
    assert_eq!(resolved.folio_daily_template.as_deref(), Some("old-daily"));
    assert_eq!(
        resolved.folio_home_sort.as_deref(),
        Some("orphan"),
        "the key written by the concurrent writer survives the retry"
    );
    assert_eq!(
        attribute_value(&updated, "folio", "home-sort"),
        Some(&json!("orphan"))
    );
    assert_eq!(
        attribute_value(&updated, "folio", "daily-template"),
        Some(&json!("old-daily"))
    );
}

#[test]
fn settings_update_keeps_the_409_when_retries_are_exhausted() {
    let head = settings_content("s-head", 200, Vec::new());
    let node = SettingsNode {
        contents: vec![head],
        conflicts_left: 10,
        update_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        load_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let mut state = State::with_node_for_test(BTreeMap::new(), Box::new(node));
    let error = state
        .update_settings(&[(HARMION_TIMEZONE.to_owned(), Some("Asia/Tokyo".to_owned()))])
        .unwrap_err();
    assert_eq!(error.code, 409);
    assert_eq!(
        error
            .data
            .as_ref()
            .and_then(|data| data.get("type"))
            .and_then(Value::as_str),
        Some("revision_conflict")
    );
}
