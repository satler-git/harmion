use super::*;
use std::os::unix::fs::PermissionsExt;

fn temp_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "wiki-store-test-{}-{}-{name}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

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
fn persistence_round_trip_and_mode() {
    let dir = temp_dir("roundtrip");
    let path = dir.join("wiki.json");
    let mut state = State::load(Some(path.clone())).unwrap();
    let created = state
        .create_page("Persisted", "body\n".to_owned(), vec![], vec![])
        .unwrap();
    drop(state);

    let state = State::load(Some(path.clone())).unwrap();
    assert_eq!(state.open(&created.id).unwrap().title, "Persisted");
    assert_eq!(state.backend_name(), "json");
    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn existing_store_is_tightened_to_0600() {
    let dir = temp_dir("tighten");
    let path = dir.join("wiki.json");
    drop(State::load(Some(path.clone())).unwrap());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o644
    );

    let _state = State::load(Some(path.clone())).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn failed_persistence_leaves_memory_and_disk_unchanged() {
    let dir = temp_dir("failed-persist");
    let path = dir.join("wiki.json");
    let mut state = State::load(Some(path.clone())).unwrap();
    let before = state.open("p-home").unwrap();
    let count = state.list().len();

    // Replace the store file with a directory. The atomic temp file can no
    // longer be renamed over it, so the write must fail without touching
    // the in-memory map (or leaving a temp file behind).
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();

    let error = state
        .create_page("Must not land", "body\n".to_owned(), vec![], vec![])
        .unwrap_err();
    assert_eq!(error.code, 500);
    assert!(error.message.contains("cannot persist"));
    assert_eq!(state.list().len(), count);
    assert_eq!(state.open("p-home").unwrap().body, before.body);
    assert_eq!(state.open("p-home").unwrap().rev, before.rev);
    let leftovers = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
        .count();
    assert_eq!(leftovers, 0);

    let _ = fs::remove_dir_all(dir);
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
    let state = State::load(None).unwrap();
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
fn search_requires_the_node_backend() {
    let mut state = State::load(None).unwrap();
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
    let mut state = State::load(None).unwrap();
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
fn raw_export_import_round_trip() {
    let source = State::load(None).unwrap();
    let dir = temp_dir("roundtrip-import");
    source.export(true, Some(&dir)).unwrap();
    let mut target = State::from_contents(BTreeMap::new());
    let report = target.import_dir(&dir).unwrap();
    assert!(report.imported >= 20, "{report:?}");
    assert_eq!(target.contents.len(), source.contents.len());
    assert_eq!(
        target.open("p-home").unwrap().title,
        source.open("p-home").unwrap().title
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn save_conflict_exposes_field_candidates() {
    let mut state = State::load(None).unwrap();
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
    let mut state = State::load(None).unwrap();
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
    assert_eq!(status["backend"], "memory");
    assert_eq!(status["contents"]["total"], 1);
    assert_eq!(status["contents"]["pages"], 1);
    assert_eq!(status["contents"]["snippets"], 0);
    assert!(status["version"].as_str().unwrap().contains('.'));
}
