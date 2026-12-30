use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::LspServer;
use crate::catalog::{CatalogStore, WatchHandle, fetch_catalog, fetch_catalog_until, retry_delay};
use crate::completion;
use crate::diagnostics;
use crate::framing::{read_message, write_message};
use crate::server::ServerClient;
use crate::test_support::{
    DUP_A_ID, DUP_TITLE, FakeServer, GOALS_ID, GOALS_TITLE, MISSING_ID, PAGE_ID, RECEIPTS_ID,
    SNIPPET_ID, SNIPPET_TITLE, named_provider, provider_entry,
};
use crate::text;
use crate::uri::wiki_uri;

fn frame(messages: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for message in messages {
        write_message(&mut bytes, message).expect("frame message");
    }
    bytes
}

fn run_lsp(messages: Vec<Value>, socket: PathBuf) -> (i32, Vec<Value>) {
    let input = frame(&messages);
    let mut output = Vec::new();
    let server = LspServer::new(Cursor::new(input), &mut output, socket);
    let (code, _) = server.run().expect("run lsp");

    let mut reader = Cursor::new(output);
    let mut frames = Vec::new();
    while let Some(message) = read_message(&mut reader).expect("read framed response") {
        frames.push(message);
    }
    (code, frames)
}

fn initialize_message(socket: Option<&Path>) -> Value {
    let mut params = json!({ "processId": null, "capabilities": {} });
    if let Some(socket) = socket {
        params["initializationOptions"] = json!({ "socket": socket.to_string_lossy() });
    }
    json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params })
}

fn did_open(uri: &str, text: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": uri,
                "languageId": "markdown",
                "version": 1,
                "text": text
            }
        }
    })
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn shutdown_and_exit() -> Vec<Value> {
    vec![
        request(90, "shutdown", json!(null)),
        json!({ "jsonrpc": "2.0", "method": "exit" }),
    ]
}

fn response(frames: &[Value], id: u64) -> &Value {
    frames
        .iter()
        .find(|message| message.get("id").and_then(Value::as_u64) == Some(id))
        .unwrap_or_else(|| panic!("missing response for id {id}: {frames:#?}"))
}

fn diagnostics_for<'a>(frames: &'a [Value], uri: &str) -> &'a [Value] {
    frames
        .iter()
        .rev()
        .filter(|message| message["method"] == "textDocument/publishDiagnostics")
        .find(|message| message["params"]["uri"] == uri)
        .and_then(|message| message["params"]["diagnostics"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_else(|| panic!("missing diagnostics for {uri}: {frames:#?}"))
}

fn codes(diagnostics: &[Value]) -> Vec<&str> {
    diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic["code"].as_str())
        .collect()
}

fn position_of(text: &str, needle: &str) -> Value {
    let byte = text.find(needle).expect("needle is in document") + 1;
    let position = text::position_at(text, byte);
    json!({ "line": position.line, "character": position.character })
}

#[test]
fn server_client_reads_list_search_open_and_backlinks() {
    let fake = FakeServer::start();
    let client = ServerClient::new(fake.path());

    let items = client.list().expect("list");
    assert!(items.iter().any(|content| content.id == PAGE_ID));

    let resolved = client
        .resolve_target(GOALS_TITLE)
        .expect("search by title")
        .expect("title resolves");
    assert_eq!(resolved.id, GOALS_ID);

    let opened = client.open(SNIPPET_ID).expect("open by id");
    assert_eq!(opened.title, SNIPPET_TITLE);
    assert_eq!(opened.language.as_deref(), Some("ledger"));

    let backlinks = client
        .workspace_backlinks(GOALS_ID)
        .expect("workspace backlinks");
    assert!(
        backlinks.iter().any(|content| content.id == PAGE_ID),
        "p-home should backlink p-goals: {backlinks:#?}"
    );
}

#[test]
fn server_client_reads_interpreter_v2_catalog_and_watch() {
    let fake = FakeServer::start();
    let client = ServerClient::new(fake.path());

    let catalog = fetch_catalog(&client).expect("catalog");
    assert_eq!(catalog.providers.len(), 3);
    assert!(!catalog.watch_epoch.is_empty());
    let transclude = catalog.find("wiki/transclude").expect("wiki/transclude");
    assert!(transclude.connected);
    assert!(transclude.reads.contains(&"wiki".to_owned()));
    assert!(transclude.input_schema.is_some());
    assert!(transclude.output_schema.is_some());
    assert!(!transclude.examples.is_empty());
    assert!(transclude.manifest_digest.is_some());

    let described = client
        .interpreter_describe("wiki/transclude")
        .expect("describe");
    assert_eq!(described["name"], "wiki/transclude");
    assert!(described["input_schema"].is_object());

    let watch = client
        .interpreter_watch(&catalog.watch_epoch, &catalog.sequence, 0)
        .expect("watch");
    assert!(!watch.changed);
    assert!(!watch.reset_required);

    let reset = client
        .interpreter_watch(&"00".repeat(32), "0", 0)
        .expect("watch reset");
    assert!(reset.reset_required);
    assert!(reset.changed);
}

#[test]
fn completion_offers_titles_providers_presets_and_kinds() {
    let fake = FakeServer::start();
    let client = ServerClient::new(fake.path());
    let index = client.list().expect("list");
    let catalog = fetch_catalog(&client).expect("catalog");

    let complete = |document: &str| {
        completion::complete(
            document,
            text::position_at(document, document.len()),
            &index,
            &catalog,
        )
        .into_iter()
        .map(|item| item.label)
        .collect::<Vec<_>>()
    };

    // `[[` after Japanese text: the UTF-16 position conversion must still land
    // inside the open link.
    assert!(complete("日本語 [[家").contains(&"家計の記録".to_owned()));
    assert!(complete("関連 ![[買").contains(&SNIPPET_TITLE.to_owned()));
    assert!(complete("[[2026").contains(&GOALS_TITLE.to_owned()));

    assert!(complete("![wiki/").contains(&"wiki/backlinks".to_owned()));
    assert!(complete("![wiki/tr").contains(&"wiki/transclude".to_owned()));
    let arguments = completion::complete(
        "![wiki/transclude(",
        text::position_at("![wiki/transclude(", "![wiki/transclude(".len()),
        &index,
        &catalog,
    );
    let labels = arguments
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"id"), "{labels:?}");
    assert!(labels.contains(&"depth"), "{labels:?}");

    assert!(complete("!```h").contains(&"hledger".to_owned()));
    assert!(complete("!```ledger|le").contains(&"ledger".to_owned()));
    assert!(!complete("!```ledger|le").contains(&"free".to_owned()));

    assert!(
        complete("[[target|lab").is_empty(),
        "labels are free text, not titles"
    );
}

#[test]
fn diagnostics_report_server_backed_errors() {
    let fake = FakeServer::start();
    let document = format!(
        "# 家計の記録\n\n[[{GOALS_TITLE}]] [[no-such-page]] ![[missing-embed]]\n\n!```ledger||{MISSING_ID}\n```\n"
    );
    let mut messages = vec![
        initialize_message(Some(fake.path())),
        did_open("wiki://p-home", &document),
    ];
    messages.extend(shutdown_and_exit());

    let (code, frames) = run_lsp(messages, fake.path().to_path_buf());
    assert_eq!(code, 0);
    let diagnostics = diagnostics_for(&frames, "wiki://p-home");
    let codes = codes(diagnostics);
    assert!(codes.contains(&"unresolved-link"), "{diagnostics:#?}");
    assert!(codes.contains(&"missing-snippet"), "{diagnostics:#?}");
    assert_eq!(
        codes
            .iter()
            .filter(|code| **code == "unresolved-link")
            .count(),
        2,
        "both the plain and embedded unresolved links should be reported: {diagnostics:#?}"
    );
}

#[test]
fn diagnostics_report_duplicate_titles() {
    let fake = FakeServer::start();
    let document = format!("# {DUP_TITLE}\n\n重複している。\n");
    let mut messages = vec![
        initialize_message(Some(fake.path())),
        did_open(&format!("wiki://{DUP_A_ID}"), &document),
    ];
    messages.extend(shutdown_and_exit());

    let (code, frames) = run_lsp(messages, fake.path().to_path_buf());
    assert_eq!(code, 0);
    let diagnostics = diagnostics_for(&frames, &format!("wiki://{DUP_A_ID}"));
    assert!(
        codes(diagnostics).contains(&"duplicate-title"),
        "{diagnostics:#?}"
    );
}

#[test]
fn diagnostics_and_navigation_degrade_without_server() {
    let absent = std::env::temp_dir().join(format!(
        "harmion-wiki-lsp-absent-{}-{}.sock",
        std::process::id(),
        12345
    ));
    let _ = std::fs::remove_file(&absent);

    let document = "!```ledger\nunclosed body\n\n[[somewhere]]\n\n![unknown/provider(id: \"x\")]\n";
    let mut messages = vec![did_open("wiki://p-home", document)];
    let position = position_of(document, "somewhere");
    let interpreter_position = position_of(document, "unknown/provider");
    messages.push(request(
        2,
        "textDocument/definition",
        json!({ "textDocument": { "uri": "wiki://p-home" }, "position": position }),
    ));
    messages.push(request(
        3,
        "textDocument/references",
        json!({ "textDocument": { "uri": "wiki://p-home" }, "position": { "line": 0, "character": 0 } }),
    ));
    messages.push(request(
        4,
        "textDocument/signatureHelp",
        json!({ "textDocument": { "uri": "wiki://p-home" }, "position": interpreter_position }),
    ));
    messages.insert(0, initialize_message(Some(&absent)));
    messages.extend(shutdown_and_exit());

    let (code, frames) = run_lsp(messages, absent);
    assert_eq!(code, 0);
    let diagnostics = diagnostics_for(&frames, "wiki://p-home");
    let codes = codes(diagnostics);
    assert!(codes.contains(&"invalid-fence"), "{diagnostics:#?}");
    assert!(!codes.contains(&"unresolved-link"), "{diagnostics:#?}");
    assert!(
        !codes.iter().any(|code| matches!(
            *code,
            "unknown-provider"
                | "missing-required-argument"
                | "invalid-argument-type"
                | "invalid-arguments"
        )),
        "disconnected server must not emit provider diagnostics: {diagnostics:#?}"
    );
    assert_eq!(response(&frames, 2)["result"], json!([]));
    assert_eq!(response(&frames, 3)["result"], json!([]));
    assert!(response(&frames, 4)["result"].is_null());
}

#[test]
fn definition_references_hover_and_completion_use_the_server_index() {
    let fake = FakeServer::start();
    let document = format!("# 家計\n\n[[{GOALS_TITLE}]]\n");
    let position = position_of(&document, GOALS_TITLE);
    let mut messages = vec![
        initialize_message(Some(fake.path())),
        did_open("wiki://p-home", &document),
    ];
    messages.push(request(
        2,
        "textDocument/definition",
        json!({ "textDocument": { "uri": "wiki://p-home" }, "position": position }),
    ));
    messages.push(request(
        3,
        "textDocument/references",
        json!({ "textDocument": { "uri": "wiki://p-home" }, "position": position }),
    ));
    messages.push(request(
        4,
        "textDocument/references",
        json!({ "textDocument": { "uri": "wiki://p-home" }, "position": { "line": 0, "character": 0 } }),
    ));
    messages.push(request(
        5,
        "textDocument/hover",
        json!({ "textDocument": { "uri": "wiki://p-home" }, "position": position }),
    ));
    messages.push(request(
        6,
        "textDocument/completion",
        json!({ "textDocument": { "uri": "wiki://p-home" }, "position": { "line": 2, "character": 2 } }),
    ));
    messages.extend(shutdown_and_exit());

    let (code, frames) = run_lsp(messages, fake.path().to_path_buf());
    assert_eq!(code, 0);

    let definition = response(&frames, 2);
    assert_eq!(definition["result"][0]["uri"], wiki_uri(GOALS_ID));

    let target_backlinks = response(&frames, 3);
    assert!(
        target_backlinks["result"]
            .as_array()
            .expect("reference array")
            .iter()
            .any(|location| location["uri"] == wiki_uri(PAGE_ID)),
        "{target_backlinks:#?}"
    );

    let page_backlinks = response(&frames, 4);
    let uris = page_backlinks["result"]
        .as_array()
        .expect("reference array")
        .iter()
        .filter_map(|location| location["uri"].as_str())
        .collect::<Vec<_>>();
    assert!(uris.contains(&wiki_uri(GOALS_ID).as_str()), "{uris:?}");
    assert!(uris.contains(&wiki_uri(RECEIPTS_ID).as_str()), "{uris:?}");

    let hover = response(&frames, 5);
    let markdown = hover["result"]["contents"]["value"]
        .as_str()
        .expect("markdown hover");
    assert!(markdown.contains(GOALS_TITLE), "{markdown}");
    assert!(markdown.contains("**type** `page`"), "{markdown}");
    assert!(markdown.contains("家計の記録を毎週見直す"), "{markdown}");

    let completion = response(&frames, 6);
    let labels = completion["result"]["items"]
        .as_array()
        .expect("completion items")
        .iter()
        .filter_map(|item| item["label"].as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&GOALS_TITLE), "{labels:?}");
    assert!(labels.contains(&"家計の記録"), "{labels:?}");
}

#[test]
fn hover_reports_snippet_metadata_and_provider_schema() {
    let fake = FakeServer::start();
    let document = format!(
        "# 家計\n\n!```hledger|ledger,free||{SNIPPET_ID}\n```\n\n![wiki/transclude(id: p-home, depth: 2)]\n"
    );
    let mut messages = vec![
        initialize_message(Some(fake.path())),
        did_open("wiki://p-home", &document),
    ];
    let fence_line = document
        .lines()
        .position(|line| line.contains(SNIPPET_ID))
        .unwrap() as u32;
    let provider_line = document
        .lines()
        .position(|line| line.contains("wiki/transclude"))
        .unwrap() as u32;
    messages.push(request(
        2,
        "textDocument/hover",
        json!({
            "textDocument": { "uri": "wiki://p-home" },
            "position": { "line": fence_line, "character": 10 }
        }),
    ));
    messages.push(request(
        3,
        "textDocument/hover",
        json!({
            "textDocument": { "uri": "wiki://p-home" },
            "position": { "line": provider_line, "character": 5 }
        }),
    ));
    messages.extend(shutdown_and_exit());

    let (code, frames) = run_lsp(messages, fake.path().to_path_buf());
    assert_eq!(code, 0);

    let fence_hover = response(&frames, 2)["result"]["contents"]["value"]
        .as_str()
        .expect("fence hover");
    assert!(fence_hover.contains(SNIPPET_TITLE), "{fence_hover}");
    assert!(
        fence_hover.contains("**format** `hledger`"),
        "{fence_hover}"
    );
    assert!(
        fence_hover.contains("**language** `ledger`"),
        "{fence_hover}"
    );

    let provider_hover = response(&frames, 3)["result"]["contents"]["value"]
        .as_str()
        .expect("provider hover");
    assert!(
        provider_hover.contains("wiki/transclude"),
        "{provider_hover}"
    );
    assert!(
        provider_hover.contains("Wiki Transclusion"),
        "{provider_hover}"
    );
    assert!(
        provider_hover.contains("Resolve a Wiki Content's transclusions"),
        "{provider_hover}"
    );
    assert!(
        provider_hover.contains("**reads** `wiki`"),
        "{provider_hover}"
    );
    assert!(
        provider_hover.contains("**connected** `true`"),
        "{provider_hover}"
    );
    assert!(
        provider_hover.contains("`id` (string, required)"),
        "{provider_hover}"
    );
    assert!(
        provider_hover.contains("`depth` (integer, optional"),
        "{provider_hover}"
    );
    assert!(provider_hover.contains("default `1`"), "{provider_hover}");
    assert!(provider_hover.contains("**Examples**"), "{provider_hover}");
    assert!(provider_hover.contains("Expand a page"), "{provider_hover}");
}

#[test]
fn initialize_advertises_the_mvp_capabilities_and_exits_cleanly() {
    let fake = FakeServer::start();
    let mut messages = vec![initialize_message(Some(fake.path()))];
    messages.extend(shutdown_and_exit());

    let (code, frames) = run_lsp(messages, fake.path().to_path_buf());
    assert_eq!(code, 0);
    let result = &response(&frames, 1)["result"];
    assert_eq!(result["capabilities"]["positionEncoding"], "utf-16");
    assert_eq!(
        result["capabilities"]["textDocumentSync"]["openClose"],
        true
    );
    assert_eq!(result["capabilities"]["definitionProvider"], true);
    assert_eq!(result["capabilities"]["referencesProvider"], true);
    let signature_triggers = result["capabilities"]["signatureHelpProvider"]["triggerCharacters"]
        .as_array()
        .expect("signature help trigger characters");
    assert!(signature_triggers.iter().any(|trigger| trigger == "("));
    assert!(signature_triggers.iter().any(|trigger| trigger == ","));
    let triggers = result["capabilities"]["completionProvider"]["triggerCharacters"]
        .as_array()
        .expect("trigger characters");
    assert!(triggers.iter().any(|trigger| trigger == "["));
    assert!(triggers.iter().any(|trigger| trigger == "!"));
    assert_eq!(result["serverInfo"]["name"], "wiki-lsp");
}

fn acme_provider() -> Value {
    provider_entry(
        "acme/report",
        "Acme Report",
        "Summarize ledger entries for a Wiki Content.",
        &["wiki", "ledger"],
        json!({
            "type": "object",
            "properties": {
                "content_id": {
                    "type": "string",
                    "description": "Starting Wiki Content ID"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 100,
                    "default": 20,
                    "description": "Maximum entries"
                },
                "mode": {
                    "type": "string",
                    "enum": ["summary", "detail"],
                    "description": "Output detail level"
                }
            },
            "required": ["content_id"],
            "additionalProperties": false
        }),
        json!({"type": "object"}),
        json!([{
            "summary": "Weekly report",
            "input": {"content_id": "p-home", "limit": 10}
        }]),
    )
}

#[test]
fn v2_manifest_drives_completion_hover_signature_help_and_diagnostics() {
    let fake = FakeServer::start_with_providers(vec![acme_provider()]);
    let client = ServerClient::new(fake.path());
    let index = client.list().expect("list");
    let catalog = fetch_catalog(&client).expect("catalog");

    let complete = |document: &str| {
        completion::complete(
            document,
            text::position_at(document, document.len()),
            &index,
            &catalog,
        )
    };

    // Provider name completion comes from the v2 catalog, not a static list.
    let provider_items = complete("![acme/");
    let provider = provider_items
        .iter()
        .find(|item| item.label == "acme/report")
        .expect("custom provider completion");
    assert!(
        provider.detail.contains("Acme Report"),
        "{:?}",
        provider.detail
    );
    assert!(
        provider.detail.contains("connected"),
        "{:?}",
        provider.detail
    );
    let documentation = provider
        .documentation
        .as_deref()
        .expect("provider documentation");
    assert!(
        documentation.contains("Summarize ledger entries"),
        "{documentation}"
    );
    assert!(documentation.contains("Weekly report"), "{documentation}");

    // Argument key completion is generated from input_schema.properties.
    let key_items = complete("![acme/report(");
    let labels = key_items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(labels.contains(&"content_id"), "{labels:?}");
    assert!(labels.contains(&"limit"), "{labels:?}");
    assert!(labels.contains(&"mode"), "{labels:?}");
    let content_id = key_items
        .iter()
        .find(|item| item.label == "content_id")
        .expect("content_id completion");
    assert!(
        content_id.detail.contains("string"),
        "{:?}",
        content_id.detail
    );
    assert!(
        content_id.detail.contains("required"),
        "{:?}",
        content_id.detail
    );
    assert!(
        content_id
            .documentation
            .as_deref()
            .is_some_and(|docs| docs.contains("Starting Wiki Content ID")),
        "{:?}",
        content_id.documentation
    );
    let limit = key_items
        .iter()
        .find(|item| item.label == "limit")
        .expect("limit completion");
    assert!(limit.detail.contains("integer"), "{:?}", limit.detail);
    assert!(limit.detail.contains("optional"), "{:?}", limit.detail);
    assert!(limit.detail.contains("default 20"), "{:?}", limit.detail);
    assert!(
        limit
            .documentation
            .as_deref()
            .is_some_and(|docs| docs.contains("Maximum entries")),
        "{:?}",
        limit.documentation
    );
    let mode = key_items
        .iter()
        .find(|item| item.label == "mode")
        .expect("mode completion");
    assert!(
        mode.documentation
            .as_deref()
            .is_some_and(|docs| docs.contains("summary") && docs.contains("detail")),
        "{:?}",
        mode.documentation
    );

    // Already supplied keys are not offered again.
    let used = complete("![acme/report(content_id: \"p-home\", ");
    let used_labels = used
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(!used_labels.contains(&"content_id"), "{used_labels:?}");
    assert!(used_labels.contains(&"limit"), "{used_labels:?}");
    assert!(used_labels.contains(&"mode"), "{used_labels:?}");

    // Enum values come from the schema.
    let enum_items = complete("![acme/report(mode: ");
    let enum_labels = enum_items
        .iter()
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    assert!(enum_labels.contains(&"summary"), "{enum_labels:?}");
    assert!(enum_labels.contains(&"detail"), "{enum_labels:?}");

    // LSP hover, completion and signature help use the same catalog.
    let document = "![acme/report(content_id: \"p-home\", limit: 5)]\n![acme/report(\n";
    let mut messages = vec![
        initialize_message(Some(fake.path())),
        did_open("wiki://p-home", document),
    ];
    messages.push(request(
        2,
        "textDocument/hover",
        json!({
            "textDocument": { "uri": "wiki://p-home" },
            "position": { "line": 0, "character": 5 }
        }),
    ));
    let end_of_second_line = json!({
        "line": 1,
        "character": document.lines().nth(1).unwrap().encode_utf16().count()
    });
    messages.push(request(
        3,
        "textDocument/completion",
        json!({
            "textDocument": { "uri": "wiki://p-home" },
            "position": end_of_second_line
        }),
    ));
    messages.push(request(
        4,
        "textDocument/signatureHelp",
        json!({
            "textDocument": { "uri": "wiki://p-home" },
            "position": end_of_second_line
        }),
    ));
    messages.extend(shutdown_and_exit());

    let (code, frames) = run_lsp(messages, fake.path().to_path_buf());
    assert_eq!(code, 0);

    let hover = response(&frames, 2)["result"]["contents"]["value"]
        .as_str()
        .expect("provider hover");
    for needle in [
        "acme/report",
        "Acme Report",
        "Summarize ledger entries",
        "**reads** `wiki`, `ledger`",
        "**connected** `true`",
        "`content_id` (string, required)",
        "`limit` (integer, optional), default `20`",
        "`mode` (string, optional), enum \"summary\", \"detail\"",
        "**Examples**",
        "Weekly report",
    ] {
        assert!(hover.contains(needle), "hover missing {needle:?}: {hover}");
    }

    let completion_labels = response(&frames, 3)["result"]["items"]
        .as_array()
        .expect("completion items")
        .iter()
        .filter_map(|item| item["label"].as_str())
        .collect::<Vec<_>>();
    assert!(
        completion_labels.contains(&"content_id"),
        "{completion_labels:?}"
    );
    assert!(
        completion_labels.contains(&"limit"),
        "{completion_labels:?}"
    );
    assert!(completion_labels.contains(&"mode"), "{completion_labels:?}");

    let signature = &response(&frames, 4)["result"];
    assert_eq!(
        signature["signatures"][0]["label"],
        "acme/report(content_id: string, limit?: integer, mode?: string)"
    );
    assert_eq!(signature["activeParameter"], 0);
    let parameters = signature["signatures"][0]["parameters"]
        .as_array()
        .expect("signature parameters");
    assert_eq!(parameters[0]["label"], "content_id: string");
    assert_eq!(parameters[1]["label"], "limit?: integer");
    assert_eq!(parameters[2]["label"], "mode?: string");
    let parameter_docs = parameters[0]["documentation"]
        .as_str()
        .expect("parameter documentation");
    assert!(
        parameter_docs.contains("Starting Wiki Content ID"),
        "{parameter_docs}"
    );
    assert!(
        parameter_docs.contains("type: `string`"),
        "{parameter_docs}"
    );
    assert!(
        parameter_docs.contains("required: `true`"),
        "{parameter_docs}"
    );

    let diagnose =
        |document: &str| diagnostics::compute(document, PAGE_ID, &index, true, Some(&catalog));

    let valid = diagnose("![acme/report(content_id: \"p-home\", limit: 5, mode: \"summary\")]");
    assert!(valid.is_empty(), "{valid:#?}");
    let valid_json = diagnose("![acme/report({\"content_id\": \"p-home\", \"limit\": 5})]");
    assert!(valid_json.is_empty(), "{valid_json:#?}");

    let missing = diagnose("![acme/report(limit: 5)]");
    assert!(
        missing
            .iter()
            .any(|diagnostic| diagnostic.code == "missing-required-argument"
                && diagnostic.message.contains("content_id")),
        "{missing:#?}"
    );
    let missing_json = diagnose("![acme/report({\"limit\": 5})]");
    assert!(
        missing_json
            .iter()
            .any(|diagnostic| diagnostic.code == "missing-required-argument"),
        "{missing_json:#?}"
    );
    let wrong_type = diagnose("![acme/report(content_id: \"p-home\", limit: \"many\")]");
    assert!(
        wrong_type.iter().any(|diagnostic| {
            diagnostic.code == "invalid-argument-type"
                && diagnostic.message.contains("limit")
                && diagnostic.message.contains("integer")
                && diagnostic.message.contains("string")
        }),
        "{wrong_type:#?}"
    );
    let bad_syntax = diagnose("![acme/report(content_id)]");
    assert!(
        bad_syntax
            .iter()
            .any(|diagnostic| diagnostic.code == "invalid-arguments"),
        "{bad_syntax:#?}"
    );
    let bad_json = diagnose("![acme/report({\"content_id\": })]");
    assert!(
        bad_json
            .iter()
            .any(|diagnostic| diagnostic.code == "invalid-arguments"),
        "{bad_json:#?}"
    );
    let unknown = diagnose("![other/provider(id: \"x\")]");
    assert!(
        unknown
            .iter()
            .any(|diagnostic| diagnostic.code == "unknown-provider"
                && diagnostic.message.contains("other/provider")),
        "{unknown:#?}"
    );
}

#[test]
fn interpreter_watch_updates_catalog_on_changed_and_reset_required() {
    let fake = FakeServer::start_with_providers(vec![named_provider("acme/alpha")]);
    let client = ServerClient::new(fake.path());
    let initial = fetch_catalog(&client).expect("initial catalog");
    assert!(initial.find("acme/alpha").is_some());

    let store = Arc::new(CatalogStore::new());
    store.replace(initial);
    let watch = WatchHandle::spawn(fake.path().to_path_buf(), Arc::clone(&store))
        .expect("watch thread starts");

    // `changed: true` refreshes the catalog.
    fake.set_providers(vec![named_provider("acme/beta")]);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = store.snapshot();
        if snapshot.catalog.find("acme/beta").is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "watch did not refresh on changed: {:?}",
            snapshot.catalog.providers
        );
        thread::sleep(Duration::from_millis(20));
    }

    // `reset_required: true` also refreshes the catalog and epoch.
    let new_epoch = "22".repeat(32);
    fake.set_providers(vec![named_provider("acme/gamma")]);
    fake.set_watch_epoch(&new_epoch);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = store.snapshot();
        if snapshot.catalog.find("acme/gamma").is_some()
            && snapshot.catalog.watch_epoch == new_epoch
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "watch did not refresh on reset_required: {:?}",
            snapshot.catalog
        );
        thread::sleep(Duration::from_millis(20));
    }

    drop(watch);
}

#[test]
fn unsupported_interpreter_rpc_degrades_without_false_provider_diagnostics() {
    let fake = FakeServer::start_unsupported();
    let document = "![unknown/provider(id: \"x\")]\n![wiki/transclude(depth: \"deep\")]\n";
    let mut messages = vec![
        initialize_message(Some(fake.path())),
        did_open("wiki://p-home", document),
    ];
    messages.push(request(
        2,
        "textDocument/completion",
        json!({
            "textDocument": { "uri": "wiki://p-home" },
            "position": { "line": 0, "character": 5 }
        }),
    ));
    messages.push(request(
        3,
        "textDocument/signatureHelp",
        json!({
            "textDocument": { "uri": "wiki://p-home" },
            "position": { "line": 0, "character": 20 }
        }),
    ));
    messages.extend(shutdown_and_exit());

    let (code, frames) = run_lsp(messages, fake.path().to_path_buf());
    assert_eq!(code, 0);
    let diagnostics = diagnostics_for(&frames, "wiki://p-home");
    let codes = codes(diagnostics);
    assert!(
        !codes.iter().any(|code| matches!(
            *code,
            "unknown-provider"
                | "missing-required-argument"
                | "invalid-argument-type"
                | "invalid-arguments"
        )),
        "501 unsupported must not emit provider diagnostics: {diagnostics:#?}"
    );
    assert_eq!(response(&frames, 2)["result"]["items"], json!([]));
    assert!(response(&frames, 3)["result"].is_null());
}

#[test]
fn watch_retry_delay_backs_off_exponentially_to_a_cap() {
    assert_eq!(retry_delay(0), Duration::from_millis(250));
    assert_eq!(retry_delay(1), Duration::from_millis(500));
    assert_eq!(retry_delay(2), Duration::from_secs(1));
    assert_eq!(retry_delay(3), Duration::from_secs(2));
    assert_eq!(retry_delay(4), Duration::from_secs(4));
    assert_eq!(retry_delay(5), Duration::from_secs(8));
    assert_eq!(retry_delay(6), Duration::from_secs(16));
    assert_eq!(retry_delay(7), Duration::from_secs(30));
    assert_eq!(retry_delay(100), Duration::from_secs(30));
    assert_eq!(retry_delay(u32::MAX), Duration::from_secs(30));
}

fn schema_less_provider(name: &str) -> Value {
    provider_entry(
        name,
        name,
        "No schema.",
        &["wiki"],
        Value::Null,
        Value::Null,
        json!([]),
    )
}

#[test]
fn catalog_fetch_stops_between_provider_descriptions() {
    let fake = FakeServer::start_with_providers(vec![
        schema_less_provider("acme/one"),
        schema_less_provider("acme/two"),
        schema_less_provider("acme/three"),
    ]);
    let client = ServerClient::new(fake.path());

    let stopped = AtomicBool::new(true);
    let error = fetch_catalog_until(&client, &stopped).expect_err("stopped fetch is interrupted");
    assert!(error.message.contains("interrupted"), "{error}");
    assert_eq!(
        fake.describe_calls(),
        0,
        "a stopped fetch must not describe providers"
    );

    let running = AtomicBool::new(false);
    let catalog = fetch_catalog_until(&client, &running).expect("unstopped fetch");
    assert_eq!(catalog.providers.len(), 3);
    assert_eq!(fake.describe_calls(), 3);
}

#[test]
fn watch_handle_drop_is_bounded_while_watch_is_blocked() {
    let fake = FakeServer::start_with_providers(vec![named_provider("acme/alpha")]);
    let client = ServerClient::new(fake.path());
    let initial = fetch_catalog(&client).expect("initial catalog");
    let store = Arc::new(CatalogStore::new());
    store.replace(initial);
    fake.set_watch_delay(Duration::from_secs(2));

    let watch = WatchHandle::spawn(fake.path().to_path_buf(), Arc::clone(&store))
        .expect("watch thread starts");
    let deadline = Instant::now() + Duration::from_secs(5);
    while fake.watch_requests() == 0 {
        assert!(Instant::now() < deadline, "watch request was not sent");
        thread::sleep(Duration::from_millis(5));
    }

    let started = Instant::now();
    drop(watch);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(1_500),
        "dropping WatchHandle blocked for {elapsed:?}"
    );
}

fn provider_with_status(name: &str, status: &str) -> Value {
    let mut provider = named_provider(name);
    provider["status"] = json!(status);
    provider
}

#[test]
fn only_approved_providers_are_completed_or_diagnosed_as_callable() {
    let statuses = ["pending", "revoked", "unregistered", "superseded"];
    let mut providers = vec![named_provider("acme/approved")];
    for status in statuses {
        providers.push(provider_with_status(&format!("acme/{status}"), status));
    }
    let fake = FakeServer::start_with_providers(providers);
    let client = ServerClient::new(fake.path());
    let index = client.list().expect("list");
    let catalog = fetch_catalog(&client).expect("catalog");

    assert!(catalog.find("acme/approved").is_some());
    for status in statuses {
        let name = format!("acme/{status}");
        assert!(catalog.find(&name).is_none(), "{name} must not be found");
        let complete = |document: &str| {
            completion::complete(
                document,
                text::position_at(document, document.len()),
                &index,
                &catalog,
            )
            .into_iter()
            .map(|item| item.label)
            .collect::<Vec<_>>()
        };
        let labels = complete("![acme/");
        assert!(labels.contains(&"acme/approved".to_owned()), "{labels:?}");
        assert!(
            !labels.contains(&name),
            "non-approved {name} was offered for completion: {labels:?}"
        );
        assert!(
            complete(&format!("![{name}(")).is_empty(),
            "non-approved {name} offered argument completion"
        );
        let diagnostics = diagnostics::compute(
            &format!("![{name}(id: \"p-home\")]"),
            PAGE_ID,
            &index,
            false,
            Some(&catalog),
        );
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "unknown-provider"
                    && diagnostic.message.contains(&name)),
            "non-approved {name} was treated as callable: {diagnostics:#?}"
        );
        assert!(
            !diagnostics.iter().any(|diagnostic| matches!(
                diagnostic.code,
                "missing-required-argument" | "invalid-argument-type" | "unknown-argument"
            )),
            "non-approved {name} had its arguments validated: {diagnostics:#?}"
        );
    }

    let approved = diagnostics::compute(
        "![acme/approved(id: \"p-home\")]",
        PAGE_ID,
        &index,
        false,
        Some(&catalog),
    );
    assert!(
        approved.is_empty(),
        "approved provider should validate normally: {approved:#?}"
    );
}

#[test]
fn diagnostics_report_unknown_arguments_when_schema_forbids_them() {
    let fake = FakeServer::start_with_providers(vec![acme_provider(), named_provider("acme/open")]);
    let client = ServerClient::new(fake.path());
    let index = client.list().expect("list");
    let catalog = fetch_catalog(&client).expect("catalog");
    let diagnose =
        |document: &str| diagnostics::compute(document, PAGE_ID, &index, false, Some(&catalog));

    let unknown = diagnose("![acme/report(content_id: \"p-home\", extra: 1)]");
    assert!(
        unknown.iter().any(|diagnostic| {
            diagnostic.code == "unknown-argument"
                && diagnostic.message.contains("extra")
                && diagnostic.message.contains("acme/report")
        }),
        "{unknown:#?}"
    );
    let unknown_json = diagnose("![acme/report({\"content_id\": \"p-home\", \"extra\": 1})]");
    assert!(
        unknown_json.iter().any(|diagnostic| {
            diagnostic.code == "unknown-argument" && diagnostic.message.contains("extra")
        }),
        "{unknown_json:#?}"
    );
    let open = diagnose("![acme/open(id: \"p-home\", extra: 1)]");
    assert!(
        open.is_empty(),
        "schemas without additionalProperties: false accept extra keys: {open:#?}"
    );
}
