//! `harmion wiki` maintenance commands.

use crate::cli::{MergePrefer, WikiCommand};
use crate::{Cli, Result, read_owner_only_file, write_protected};
use harmion_client::{
    ManagementClient,
    protocol::{
        self, Command, EditToken, MAX_RECORD_BYTES, ReadView, RequestId, SaveRequest,
        batch::{
            BatchOperation, MAX_BATCH_OPERATIONS, SaveBatch, decode_save_batch, encode_save_batch,
        },
        domain::{AttributeValue, ContentId, Field, Number, Value},
        hex,
        query::{Condition, QueryCursor},
        unhex,
    },
    random_id,
};
use harmion_wiki_core::{
    AttrKey, AttributeConflict, AttributeRewrite, DuplicateGroup, LinkRewrite, MergeBlocker,
    MergePlan, MergePreference, MergeValue, MergeWarning, PageSummary, WikiPage,
    find_duplicate_groups, plan_page_merge, reference_counts,
};
use serde_json::{Value as Json, json};
use std::{collections::BTreeMap, path::Path};

const QUERY_LIMIT: u32 = 32;

struct LoadedPage {
    page: WikiPage,
    token: EditToken,
    issues: Vec<String>,
}

impl LoadedPage {
    fn id(&self) -> &str {
        &self.page.id
    }
}

struct MergeReport {
    dry_run: bool,
    executed: bool,
    source: PageSummary,
    target: PageSummary,
    plan: MergePlan,
    blockers: Vec<MergeBlocker>,
    batch_operations: usize,
    batch_bytes: Option<usize>,
    target_record_bytes: usize,
    titles: BTreeMap<String, String>,
    request_file: Option<String>,
    request_id: Option<String>,
    receipt: Option<Json>,
}

pub(crate) async fn run(cli: &Cli, directory: Option<&Path>, command: &WikiCommand) -> Result<()> {
    if cli.app_token_file.is_some() {
        return Err("wiki commands use the owner management plane; remove --app-token-file".into());
    }
    let management = management_client(cli, directory)?;
    match command {
        WikiCommand::Duplicates { near, json } => duplicates(&management, *near, *json).await,
        WikiCommand::Merge {
            from,
            into,
            dry_run,
            request_file,
            prefer,
            json,
        } => {
            merge(
                &management,
                from,
                into,
                *dry_run,
                request_file.as_deref(),
                *prefer,
                *json,
            )
            .await
        }
    }
}

fn management_client(cli: &Cli, directory: Option<&Path>) -> Result<ManagementClient> {
    match &cli.ssh {
        Some(host) => Ok(ManagementClient::ssh(
            host.clone(),
            cli.node.clone().unwrap_or_else(|| "main".to_owned()),
        )),
        None => Ok(ManagementClient::from_directory(
            directory.ok_or("node directory is unavailable")?,
        )?),
    }
}

async fn duplicates(management: &ManagementClient, near: bool, json_output: bool) -> Result<()> {
    let loaded = load_contents(management).await?;
    let pages = pages_in(&loaded);
    let references = reference_counts(&pages);
    let summaries: Vec<PageSummary> = pages
        .iter()
        .map(|page| page.summary(references.get(&page.id).copied().unwrap_or(0)))
        .collect();
    let groups = find_duplicate_groups(&summaries, near);
    let report = json!({
        "kind": "wiki-duplicates",
        "pages": summaries.len(),
        "near": near,
        "groups": groups.iter().map(duplicate_group_json).collect::<Vec<_>>(),
    });
    if json_output {
        print_json(&report)?;
    } else {
        print_duplicates_human(&groups, summaries.len(), near);
    }
    Ok(())
}

async fn merge(
    management: &ManagementClient,
    from: &str,
    into: &str,
    dry_run: bool,
    request_file: Option<&str>,
    prefer: Option<MergePrefer>,
    json_output: bool,
) -> Result<()> {
    let source_id = canonical_id(from)?;
    let target_id = canonical_id(into)?;

    if let Some(path) = request_file
        && Path::new(path).exists()
    {
        return replay_request(management, path, &source_id, &target_id, json_output).await;
    }

    let loaded = load_contents(management).await?;
    let source_loaded = loaded.get(&source_id);
    let target_loaded = loaded.get(&target_id);
    let mut missing_blockers = Vec::new();
    match source_loaded {
        None => missing_blockers.push(MergeBlocker {
            code: "source_not_found",
            message: format!("source Content {source_id} was not found"),
        }),
        Some(source) if !source.page.is_page => missing_blockers.push(MergeBlocker {
            code: "source_not_page",
            message: format!("source Content {source_id} is not a wiki page"),
        }),
        Some(source) if !source.issues.is_empty() => {
            missing_blockers.extend(source.issues.iter().map(|issue| MergeBlocker {
                code: "page_structure",
                message: format!("source {source_id}: {issue}"),
            }));
        }
        _ => {}
    }
    match target_loaded {
        None => missing_blockers.push(MergeBlocker {
            code: "target_not_found",
            message: format!("target Content {target_id} was not found"),
        }),
        Some(target) if !target.page.is_page => missing_blockers.push(MergeBlocker {
            code: "target_not_page",
            message: format!("target Content {target_id} is not a wiki page"),
        }),
        Some(target) if !target.issues.is_empty() => {
            missing_blockers.extend(target.issues.iter().map(|issue| MergeBlocker {
                code: "page_structure",
                message: format!("target {target_id}: {issue}"),
            }));
        }
        _ => {}
    }
    if !missing_blockers.is_empty() {
        emit_blocked(
            &source_id,
            &target_id,
            dry_run,
            &missing_blockers,
            json_output,
        )?;
        return Err("wiki merge blocked".into());
    }

    let pages = pages_in(&loaded);
    let references = reference_counts(&pages);
    let source_plan_id = source_id.clone();
    let target_plan_id = target_id.clone();
    let preference = prefer.map(|prefer| match prefer {
        MergePrefer::Target => MergePreference::Target,
        MergePrefer::Source => MergePreference::Source,
    });
    let plan = plan_page_merge(&pages, &target_plan_id, &source_plan_id, preference);

    let target_record_bytes = estimate_record_bytes(&plan.target);
    let mut blockers = plan.blockers.clone();
    if target_record_bytes > MAX_RECORD_BYTES {
        blockers.push(MergeBlocker {
            code: "record_too_large",
            message: format!(
                "merged target record is estimated at {target_record_bytes} bytes (limit {MAX_RECORD_BYTES})"
            ),
        });
    }

    // A self-merge is rejected before any batch can be built.
    let same_page = source_id == target_id;
    let mut batch_operations = 0usize;
    let mut batch_bytes = None;
    if !same_page {
        match build_batch(&plan, &loaded, RequestId([0; 32])) {
            Ok(planned) => {
                batch_operations = planned.operations.len();
                if batch_operations > MAX_BATCH_OPERATIONS {
                    blockers.push(MergeBlocker {
                        code: "batch_too_many_operations",
                        message: format!(
                            "merge needs {batch_operations} operations; limit is {MAX_BATCH_OPERATIONS}"
                        ),
                    });
                }
                match encoded_batch_len(&planned) {
                    Ok(bytes) => {
                        batch_bytes = Some(bytes);
                        if bytes > MAX_RECORD_BYTES {
                            blockers.push(MergeBlocker {
                                code: "batch_too_large",
                                message: format!(
                                    "encoded save-batch is {bytes} bytes; limit is {MAX_RECORD_BYTES}"
                                ),
                            });
                        }
                    }
                    Err(error) => blockers.push(MergeBlocker {
                        code: "batch_encode",
                        message: error,
                    }),
                }
            }
            Err(error) => blockers.push(MergeBlocker {
                code: "batch_encode",
                message: error,
            }),
        }
    }

    let source_summary = plan
        .source
        .summary(references.get(&plan.source.id).copied().unwrap_or(0));
    let target_summary = plan.target_original.summary(
        references
            .get(&plan.target_original.id)
            .copied()
            .unwrap_or(0),
    );
    let titles: BTreeMap<String, String> = pages
        .iter()
        .map(|page| (page.id.clone(), page.title.clone()))
        .collect();
    let mut report = MergeReport {
        dry_run,
        executed: false,
        source: source_summary,
        target: target_summary,
        plan,
        blockers,
        batch_operations,
        batch_bytes,
        target_record_bytes,
        titles,
        request_file: request_file.map(str::to_owned),
        request_id: None,
        receipt: None,
    };

    if !report.blockers.is_empty() {
        emit_merge_report(&report, json_output)?;
        return Err("wiki merge blocked".into());
    }

    if dry_run {
        emit_merge_report(&report, json_output)?;
        return Ok(());
    }

    let path = request_file.ok_or("wiki merge requires --request-file")?;
    let request_id = RequestId(random_id()?);
    let batch = build_batch(&report.plan, &loaded, request_id)
        .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;
    let bytes = encode_save_batch(&batch).map_err(|_| "cannot encode save-batch")?;
    write_protected(path, &bytes)?;
    let receipt = management.call("save-batch", &bytes).await?;
    report.request_id = Some(hex(&request_id.0));
    report.receipt = Some(receipt);
    report.executed = true;
    report.dry_run = false;
    emit_merge_report(&report, json_output)?;
    Ok(())
}

async fn replay_request(
    management: &ManagementClient,
    path: &str,
    source_id: &str,
    target_id: &str,
    json_output: bool,
) -> Result<()> {
    let bytes = read_owner_only_file(path, MAX_RECORD_BYTES)?;
    let batch = decode_save_batch(&bytes)
        .map_err(|_| "request file is not a valid save-batch request".to_owned())?;
    validate_replay_batch(&batch, source_id, target_id)?;
    let receipt = management.call("save-batch", &bytes).await?;
    let report = json!({
        "kind": "wiki-merge",
        "ok": true,
        "replayed": true,
        "request_file": path,
        "source_id": source_id,
        "target_id": target_id,
        "request_id": hex(&batch.request_id.0),
        "receipt": receipt,
    });
    if json_output {
        print_json(&report)?;
    } else {
        println!("replayed save-batch {}", hex(&batch.request_id.0));
        println!("request file: {path}");
        println!("receipt: {}", serde_json::to_string(&report["receipt"])?);
    }
    Ok(())
}

fn validate_replay_batch(batch: &SaveBatch, source_id: &str, target_id: &str) -> Result<()> {
    let mut target_edit = false;
    let mut deletes = Vec::new();
    for operation in &batch.operations {
        let id = hex(&operation.content_id.0);
        match &operation.command {
            Command::Edit { .. } if id == target_id => target_edit = true,
            Command::Delete { .. } => deletes.push(id),
            _ => {}
        }
    }
    if deletes != [source_id.to_owned()] {
        return Err("request file does not delete the --from Content".into());
    }
    if !target_edit {
        return Err("request file does not edit the --into Content".into());
    }
    Ok(())
}

fn emit_blocked(
    source_id: &str,
    target_id: &str,
    dry_run: bool,
    blockers: &[MergeBlocker],
    json_output: bool,
) -> Result<()> {
    if json_output {
        print_json(&json!({
            "kind": "wiki-merge",
            "ok": false,
            "dry_run": dry_run,
            "executed": false,
            "source_id": source_id,
            "target_id": target_id,
            "blockers": blockers_json(blockers),
        }))?;
    } else {
        println!(
            "merge {source_id} -> {target_id}: BLOCKED{}",
            if dry_run { " (dry-run)" } else { "" }
        );
        for blocker in blockers {
            println!("  [{}] {}", blocker.code, blocker.message);
        }
    }
    Ok(())
}

fn emit_merge_report(report: &MergeReport, json_output: bool) -> Result<()> {
    if json_output {
        print_json(&merge_report_json(report))?;
    } else {
        print_merge_human(report);
    }
    Ok(())
}

fn print_json(value: &Json) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn canonical_id(value: &str) -> Result<String> {
    let value = value.trim();
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Content ID must be 64 hex characters".into());
    }
    let id = unhex::<32>(value).map_err(|_| "Content ID must be 64 hex characters")?;
    Ok(hex(&id))
}

async fn load_contents(management: &ManagementClient) -> Result<BTreeMap<String, LoadedPage>> {
    let mut out = BTreeMap::new();
    let mut cursor: Option<QueryCursor> = None;
    loop {
        let value = match cursor {
            Some(cursor) => management.query_next(cursor, QUERY_LIMIT).await?,
            None => {
                management
                    .query(Condition::Kind("wiki".to_owned()), QUERY_LIMIT)
                    .await?
            }
        };
        let items = value
            .get("items")
            .and_then(Json::as_array)
            .ok_or("query response has no items array")?;
        for item in items {
            let view = protocol::decode_read_view(item)
                .map_err(|_| "query response contains an invalid ReadView")?;
            let loaded = loaded_from_view(&view)?;
            out.insert(loaded.id().to_owned(), loaded);
        }
        cursor = next_cursor(&value)?;
        if cursor.is_none() {
            break;
        }
    }
    Ok(out)
}

fn next_cursor(value: &Json) -> Result<Option<QueryCursor>> {
    let Some(text) = value.get("next").and_then(Json::as_str) else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(None);
    }
    let bytes = unhex::<32>(text).map_err(|_| "query response has an invalid next cursor")?;
    Ok(Some(QueryCursor(bytes)))
}

fn loaded_from_view(view: &ReadView) -> Result<LoadedPage> {
    let mut attributes: BTreeMap<AttrKey, MergeValue> = view
        .content
        .attributes
        .iter()
        .map(|(key, value)| {
            (
                (key.namespace.clone(), key.key.clone()),
                merge_value_from(value),
            )
        })
        .collect();
    let mut issues = Vec::new();

    let title_key = ("wiki".to_owned(), "title".to_owned());
    let title = match attributes.get(&title_key) {
        Some(MergeValue::String(title)) => {
            let title = title.clone();
            attributes.remove(&title_key);
            title
        }
        Some(_) => {
            issues.push("wiki.title is not a string".to_owned());
            String::new()
        }
        None => String::new(),
    };
    let aliases = take_string_list(
        &mut attributes,
        &("wiki".to_owned(), "aliases".to_owned()),
        "wiki.aliases",
        &mut issues,
    );
    let tags = take_string_list(
        &mut attributes,
        &("wiki".to_owned(), "tags".to_owned()),
        "wiki.tags",
        &mut issues,
    );
    let page_type = attributes
        .get(&("wiki".to_owned(), "type".to_owned()))
        .and_then(MergeValue::as_str)
        .unwrap_or_default()
        .to_owned();
    let kinds = view.content.kinds.clone();
    let is_page = page_type == "page" && kinds.contains("wiki");
    if is_page && title.is_empty() {
        issues.push("page has no string wiki.title".to_owned());
    }
    let created = attributes
        .get(&("wiki".to_owned(), "created_at".to_owned()))
        .and_then(|value| match value {
            MergeValue::String(value) => Some(value.clone()),
            MergeValue::Number(value) => Some(value.clone()),
            _ => None,
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| utc_date_from_micros(view.created_at));
    let updated_label = attributes
        .get(&("wiki".to_owned(), "updated_label".to_owned()))
        .and_then(MergeValue::as_str)
        .unwrap_or_default()
        .to_owned();
    let page = WikiPage {
        id: hex(&view.content.id.0),
        title,
        aliases,
        tags,
        kinds,
        attributes,
        body: view.content.body.clone(),
        created,
        created_at: view.created_at,
        updated_at: view.updated_at,
        updated_label,
        is_page,
        conflicted: !view.conflicts.is_empty() || view.deletion_conflict,
    };
    Ok(LoadedPage {
        page,
        token: view.edit_token.clone(),
        issues,
    })
}

fn take_string_list(
    attributes: &mut BTreeMap<AttrKey, MergeValue>,
    key: &AttrKey,
    label: &str,
    issues: &mut Vec<String>,
) -> Vec<String> {
    match attributes.get(key).cloned() {
        None => Vec::new(),
        Some(MergeValue::Array(items)) => {
            let mut out = Vec::new();
            let mut ok = true;
            for item in items {
                match item {
                    MergeValue::String(value) => out.push(value),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                attributes.remove(key);
                out
            } else {
                issues.push(format!("{label} is not an array of strings"));
                Vec::new()
            }
        }
        Some(_) => {
            issues.push(format!("{label} is not an array of strings"));
            Vec::new()
        }
    }
}

fn merge_value_from(value: &AttributeValue) -> MergeValue {
    match value {
        AttributeValue::Null => MergeValue::Null,
        AttributeValue::Bool(value) => MergeValue::Bool(*value),
        AttributeValue::Number(value) => MergeValue::Number(value.to_string()),
        AttributeValue::String(value) => MergeValue::String(value.clone()),
        AttributeValue::Array(items) => {
            MergeValue::Array(items.iter().map(merge_value_from).collect())
        }
        AttributeValue::Object(map) => MergeValue::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), merge_value_from(value)))
                .collect(),
        ),
    }
}

fn attribute_value_from(value: &MergeValue) -> std::result::Result<AttributeValue, String> {
    Ok(match value {
        MergeValue::Null => AttributeValue::Null,
        MergeValue::Bool(value) => AttributeValue::Bool(*value),
        MergeValue::Number(value) => AttributeValue::Number(
            value
                .parse::<Number>()
                .map_err(|_| format!("attribute contains an invalid number {value:?}"))?,
        ),
        MergeValue::String(value) => AttributeValue::String(value.clone()),
        MergeValue::Array(items) => AttributeValue::Array(
            items
                .iter()
                .map(attribute_value_from)
                .collect::<std::result::Result<Vec<_>, _>>()?,
        ),
        MergeValue::Object(map) => AttributeValue::Object(
            map.iter()
                .map(|(key, value)| Ok((key.clone(), attribute_value_from(value)?)))
                .collect::<std::result::Result<BTreeMap<_, _>, String>>()?,
        ),
    })
}

fn pages_in(loaded: &BTreeMap<String, LoadedPage>) -> Vec<WikiPage> {
    loaded
        .values()
        .filter(|loaded| loaded.page.is_page)
        .map(|loaded| loaded.page.clone())
        .collect()
}

fn build_batch(
    plan: &MergePlan,
    loaded: &BTreeMap<String, LoadedPage>,
    request_id: RequestId,
) -> std::result::Result<SaveBatch, String> {
    let mut operations = Vec::new();

    for edit in &plan.edits {
        let page = loaded
            .get(&edit.id)
            .ok_or_else(|| format!("page {} disappeared from the snapshot", edit.id))?;
        let mut fields = BTreeMap::new();
        if edit.body_changed {
            fields.insert(Field::Body, Value::Body(edit.body.clone()));
        }
        for (key, value) in &edit.attribute_changes {
            fields.insert(
                Field::Attribute {
                    namespace: key.0.clone(),
                    key: key.1.clone(),
                },
                Value::Attribute(attribute_value_from(value)?),
            );
        }
        if fields.is_empty() {
            continue;
        }
        operations.push(BatchOperation {
            content_id: ContentId(
                unhex::<32>(&edit.id).map_err(|_| "invalid page Content ID".to_owned())?,
            ),
            command: Command::Edit {
                token: page.token.clone(),
                fields,
            },
        });
    }

    let target = loaded
        .get(&plan.target.id)
        .ok_or_else(|| "target page disappeared from the snapshot".to_owned())?;
    let mut fields = BTreeMap::new();
    if plan.target.body != plan.target_original.body {
        fields.insert(Field::Body, Value::Body(plan.target.body.clone()));
    }
    // Pin the title with a same-value edit. A concurrent title change then
    // becomes a field conflict and rejects the whole save-batch.
    fields.insert(
        Field::Attribute {
            namespace: "wiki".to_owned(),
            key: "title".to_owned(),
        },
        Value::Attribute(AttributeValue::String(plan.target_original.title.clone())),
    );
    if plan.target.aliases != plan.target_original.aliases {
        fields.insert(
            Field::Attribute {
                namespace: "wiki".to_owned(),
                key: "aliases".to_owned(),
            },
            Value::Attribute(AttributeValue::Array(
                plan.target
                    .aliases
                    .iter()
                    .cloned()
                    .map(AttributeValue::String)
                    .collect(),
            )),
        );
    }
    if plan.target.tags != plan.target_original.tags {
        fields.insert(
            Field::Attribute {
                namespace: "wiki".to_owned(),
                key: "tags".to_owned(),
            },
            Value::Attribute(AttributeValue::Array(
                plan.target
                    .tags
                    .iter()
                    .cloned()
                    .map(AttributeValue::String)
                    .collect(),
            )),
        );
    }
    for (key, value) in &plan.target.attributes {
        if plan.target_original.attributes.get(key) != Some(value) {
            fields.insert(
                Field::Attribute {
                    namespace: key.0.clone(),
                    key: key.1.clone(),
                },
                Value::Attribute(attribute_value_from(value)?),
            );
        }
    }
    operations.push(BatchOperation {
        content_id: ContentId(
            unhex::<32>(&plan.target.id).map_err(|_| "invalid page Content ID".to_owned())?,
        ),
        command: Command::Edit {
            token: target.token.clone(),
            fields,
        },
    });

    let source = loaded
        .get(&plan.source.id)
        .ok_or_else(|| "source page disappeared from the snapshot".to_owned())?;
    operations.push(BatchOperation {
        content_id: ContentId(
            unhex::<32>(&plan.source.id).map_err(|_| "invalid page Content ID".to_owned())?,
        ),
        command: Command::Delete {
            token: source.token.clone(),
        },
    });

    Ok(SaveBatch {
        request_id,
        operations,
    })
}

fn encoded_batch_len(batch: &SaveBatch) -> std::result::Result<usize, String> {
    let mut total = 4usize + 4 + 32 + 4;
    for operation in &batch.operations {
        let request = SaveRequest {
            request_id: batch.request_id,
            content_id: operation.content_id,
            command: operation.command.clone(),
        };
        let hrq = protocol::encode_save_request(&request)
            .map_err(|_| "save-batch operation exceeds the 1 MiB record limit".to_owned())?;
        if hrq.len() < 40 {
            return Err("encoded save request is too short".to_owned());
        }
        let operation_len = 4 + 4 + (hrq.len() - 40);
        total = total
            .checked_add(operation_len)
            .ok_or_else(|| "save-batch size overflow".to_owned())?;
    }
    Ok(total)
}

fn estimate_record_bytes(page: &WikiPage) -> usize {
    let mut size = page.body.len() + page.title.len() + 512;
    for kind in &page.kinds {
        size = size.saturating_add(kind.len() + 8);
    }
    for value in page.aliases.iter().chain(page.tags.iter()) {
        size = size.saturating_add(value.len() + 4);
    }
    for (key, value) in &page.attributes {
        size = size
            .saturating_add(key.0.len() + key.1.len() + 16)
            .saturating_add(merge_value_size(value));
    }
    size
}

fn merge_value_size(value: &MergeValue) -> usize {
    match value {
        MergeValue::Null | MergeValue::Bool(_) => 1,
        MergeValue::Number(value) => value.len(),
        MergeValue::String(value) => value.len() + 4,
        MergeValue::Array(items) => 4 + items.iter().map(merge_value_size).sum::<usize>(),
        MergeValue::Object(map) => {
            4 + map
                .iter()
                .map(|(key, value)| key.len() + 4 + merge_value_size(value))
                .sum::<usize>()
        }
    }
}

fn duplicate_group_json(group: &DuplicateGroup) -> Json {
    json!({
        "kind": group.kind.as_str(),
        "name": group.name,
        "pages": group.pages.iter().map(summary_json).collect::<Vec<_>>(),
    })
}

fn summary_json(summary: &PageSummary) -> Json {
    json!({
        "id": summary.id,
        "title": summary.title,
        "aliases": summary.aliases,
        "tags": summary.tags,
        "kinds": summary.kinds.iter().cloned().collect::<Vec<_>>(),
        "created": summary.created,
        "created_at": summary.created_at,
        "updated_at": summary.updated_at,
        "updated_label": summary.updated_label,
        "body_bytes": summary.body_bytes,
        "references": summary.references,
    })
}

fn rewrite_json(rewrite: &LinkRewrite) -> Json {
    json!({
        "line": rewrite.line,
        "start": rewrite.start,
        "end": rewrite.end,
        "before": rewrite.before,
        "after": rewrite.after,
    })
}

fn attribute_key_json(key: &AttrKey) -> Json {
    json!({"namespace": key.0, "key": key.1})
}

fn attribute_rewrite_json(rewrite: &AttributeRewrite) -> Json {
    json!({
        "key": attribute_key_json(&rewrite.key),
        "before": merge_value_json(&rewrite.before),
        "after": merge_value_json(&rewrite.after),
    })
}

fn attributes_json(attributes: &BTreeMap<AttrKey, MergeValue>) -> Json {
    Json::Array(
        attributes
            .iter()
            .map(|(key, value)| {
                json!({
                    "namespace": key.0,
                    "key": key.1,
                    "value": merge_value_json(value),
                })
            })
            .collect(),
    )
}

fn merge_value_json(value: &MergeValue) -> Json {
    match value {
        MergeValue::Null => Json::Null,
        MergeValue::Bool(value) => Json::Bool(*value),
        MergeValue::Number(value) => {
            serde_json::from_str(value).unwrap_or_else(|_| Json::String(value.clone()))
        }
        MergeValue::String(value) => Json::String(value.clone()),
        MergeValue::Array(items) => Json::Array(items.iter().map(merge_value_json).collect()),
        MergeValue::Object(map) => Json::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), merge_value_json(value)))
                .collect(),
        ),
    }
}

fn conflict_json(conflict: &AttributeConflict) -> Json {
    let (decision, adopted, discarded) = match conflict.decision {
        Some(MergePreference::Target) => (
            "target",
            Some(merge_value_json(&conflict.target)),
            Some(merge_value_json(&conflict.source)),
        ),
        Some(MergePreference::Source) => (
            "source",
            Some(merge_value_json(&conflict.source)),
            Some(merge_value_json(&conflict.target)),
        ),
        None => ("blocked", None, None),
    };
    json!({
        "key": attribute_key_json(&conflict.key),
        "target": merge_value_json(&conflict.target),
        "source": merge_value_json(&conflict.source),
        "decision": decision,
        "adopted": adopted,
        "discarded": discarded,
    })
}

fn warning_json(warning: &MergeWarning) -> Json {
    json!({
        "page_id": warning.page_id,
        "kind": warning.kind.as_str(),
        "line": warning.line,
        "attribute": warning.attribute.as_ref().map(attribute_key_json),
        "message": warning.message,
        "excerpt": warning.excerpt,
    })
}

fn blockers_json(blockers: &[MergeBlocker]) -> Json {
    Json::Array(
        blockers
            .iter()
            .map(|blocker| json!({"code": blocker.code, "message": blocker.message}))
            .collect(),
    )
}

fn merge_report_json(report: &MergeReport) -> Json {
    let target_attribute_changes: BTreeMap<AttrKey, MergeValue> = report
        .plan
        .target
        .attributes
        .iter()
        .filter(|(key, value)| report.plan.target_original.attributes.get(*key) != Some(*value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let edits: Vec<Json> = report
        .plan
        .edits
        .iter()
        .map(|edit| {
            json!({
                "id": edit.id,
                "title": report.titles.get(&edit.id),
                "body_changed": edit.body_changed,
                "body_after": edit.body,
                "body_replacements": edit.body_replacements.iter().map(rewrite_json).collect::<Vec<_>>(),
                "attribute_changes": attributes_json(&edit.attribute_changes),
                "attribute_rewrites": edit.attribute_rewrites.iter().map(attribute_rewrite_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "kind": "wiki-merge",
        "ok": report.blockers.is_empty(),
        "dry_run": report.dry_run,
        "executed": report.executed,
        "source": summary_json(&report.source),
        "target": summary_json(&report.target),
        "plan": {
            "append_source_body": report.plan.append_source_body,
            "target_body_before": report.plan.target_original.body,
            "target_body_after": report.plan.target.body,
            "target_body_replacements": report.plan.target_body_replacements.iter().map(rewrite_json).collect::<Vec<_>>(),
            "source_body_replacements": report.plan.source_body_replacements.iter().map(rewrite_json).collect::<Vec<_>>(),
            "target_attribute_rewrites": report.plan.target_attribute_rewrites.iter().map(attribute_rewrite_json).collect::<Vec<_>>(),
            "source_attribute_rewrites": report.plan.source_attribute_rewrites.iter().map(attribute_rewrite_json).collect::<Vec<_>>(),
            "target_attribute_changes": attributes_json(&target_attribute_changes),
            "target_attributes": attributes_json(&report.plan.target.attributes),
            "target_aliases_before": report.plan.target_original.aliases,
            "target_aliases": report.plan.target.aliases,
            "target_tags_before": report.plan.target_original.tags,
            "target_tags": report.plan.target.tags,
            "target_kinds": report.plan.target.kinds.iter().cloned().collect::<Vec<_>>(),
            "edits": edits,
            "attribute_conflicts": report.plan.attribute_conflicts.iter().map(conflict_json).collect::<Vec<_>>(),
            "warnings": report.plan.warnings.iter().map(warning_json).collect::<Vec<_>>(),
        },
        "blockers": blockers_json(&report.blockers),
        "batch": {
            "operations": report.batch_operations,
            "bytes": report.batch_bytes,
            "limit_operations": MAX_BATCH_OPERATIONS,
            "limit_bytes": MAX_RECORD_BYTES,
            "target_record_bytes": report.target_record_bytes,
            "limit_record_bytes": MAX_RECORD_BYTES,
        },
        "request_file": report.request_file,
        "request_id": report.request_id,
        "receipt": report.receipt,
    })
}

fn print_duplicates_human(groups: &[DuplicateGroup], pages: usize, near: bool) {
    println!("wiki pages: {pages}");
    if groups.is_empty() {
        println!(
            "no duplicate candidates{}",
            if near { " (including near)" } else { "" }
        );
        return;
    }
    for group in groups {
        println!(
            "{} {:?} ({} pages)",
            group.kind.as_str(),
            group.name,
            group.pages.len()
        );
        for page in &group.pages {
            println!(
                "  {}  title={:?} created={} updated_at={} bytes={} refs={} aliases={:?} tags={:?} kinds={:?}",
                page.id,
                page.title,
                page.created,
                page.updated_at,
                page.body_bytes,
                page.references,
                page.aliases,
                page.tags,
                page.kinds.iter().collect::<Vec<_>>(),
            );
        }
    }
}

fn print_merge_human(report: &MergeReport) {
    let status = if report.blockers.is_empty() {
        "OK"
    } else {
        "BLOCKED"
    };
    let mode = if report.executed {
        "executed"
    } else if report.dry_run {
        "dry-run"
    } else {
        "planned"
    };
    println!(
        "merge {} -> {}: {status} ({mode})",
        report.plan.source.id, report.plan.target.id
    );
    println!(
        "source: {} title={:?} created={} updated_at={} bytes={} refs={} aliases={:?} tags={:?} kinds={:?}",
        report.source.id,
        report.source.title,
        report.source.created,
        report.source.updated_at,
        report.source.body_bytes,
        report.source.references,
        report.source.aliases,
        report.source.tags,
        report.source.kinds.iter().collect::<Vec<_>>()
    );
    println!(
        "target: {} title={:?} created={} updated_at={} bytes={} refs={} aliases={:?} tags={:?} kinds={:?}",
        report.target.id,
        report.target.title,
        report.target.created,
        report.target.updated_at,
        report.target.body_bytes,
        report.target.references,
        report.target.aliases,
        report.target.tags,
        report.target.kinds.iter().collect::<Vec<_>>()
    );
    println!(
        "target body: append_source_body={} replacements={} source_replacements={}",
        report.plan.append_source_body,
        report.plan.target_body_replacements.len(),
        report.plan.source_body_replacements.len()
    );
    println!("target body before:\n{}", report.plan.target_original.body);
    println!("target body after:\n{}", report.plan.target.body);
    println!(
        "target result: aliases={:?} tags={:?} kinds={:?}",
        report.plan.target.aliases,
        report.plan.target.tags,
        report.plan.target.kinds.iter().collect::<Vec<_>>()
    );
    println!("target attributes after:");
    for (key, value) in &report.plan.target.attributes {
        println!("  {}.{} = {}", key.0, key.1, merge_value_json(value));
    }
    if !report.plan.target_body_replacements.is_empty() {
        println!("target body replacements:");
        for rewrite in &report.plan.target_body_replacements {
            println!(
                "  line {}: {:?} -> {:?}",
                rewrite.line, rewrite.before, rewrite.after
            );
        }
    }
    if !report.plan.source_body_replacements.is_empty() {
        println!("source body replacements:");
        for rewrite in &report.plan.source_body_replacements {
            println!(
                "  line {}: {:?} -> {:?}",
                rewrite.line, rewrite.before, rewrite.after
            );
        }
    }
    if report.plan.target.aliases != report.plan.target_original.aliases {
        println!(
            "aliases: {:?} -> {:?}",
            report.plan.target_original.aliases, report.plan.target.aliases
        );
    }
    if report.plan.target.tags != report.plan.target_original.tags {
        println!(
            "tags: {:?} -> {:?}",
            report.plan.target_original.tags, report.plan.target.tags
        );
    }
    if report.plan.target.attributes != report.plan.target_original.attributes {
        println!("target attribute changes:");
        for (key, value) in &report.plan.target.attributes {
            if report.plan.target_original.attributes.get(key) != Some(value) {
                println!("  {}.{} = {}", key.0, key.1, merge_value_json(value));
            }
        }
    }
    for edit in &report.plan.edits {
        println!(
            "edit {} {:?} body_changed={} attr_changes={}",
            edit.id,
            report.titles.get(&edit.id),
            edit.body_changed,
            edit.attribute_changes.len()
        );
        for rewrite in &edit.attribute_rewrites {
            println!(
                "  attribute {}.{}: {} -> {}",
                rewrite.key.0,
                rewrite.key.1,
                merge_value_json(&rewrite.before),
                merge_value_json(&rewrite.after)
            );
        }
        if edit.body_changed {
            for rewrite in &edit.body_replacements {
                println!(
                    "  line {}: {:?} -> {:?}",
                    rewrite.line, rewrite.before, rewrite.after
                );
            }
        }
    }
    for conflict in &report.plan.attribute_conflicts {
        println!(
            "attribute conflict {}.{}: target={} source={} decision={}",
            conflict.key.0,
            conflict.key.1,
            merge_value_json(&conflict.target),
            merge_value_json(&conflict.source),
            match conflict.decision {
                Some(MergePreference::Target) => "target",
                Some(MergePreference::Source) => "source",
                None => "blocked",
            }
        );
    }
    for warning in &report.plan.warnings {
        println!(
            "warning [{}] {} line={:?} attribute={:?} {}: {}",
            warning.kind.as_str(),
            warning.page_id,
            warning.line,
            warning.attribute,
            warning.message,
            warning.excerpt
        );
    }
    for blocker in &report.blockers {
        println!("blocker [{}] {}", blocker.code, blocker.message);
    }
    println!(
        "batch: operations={}/{} bytes={:?} target_record_bytes={}/{}",
        report.batch_operations,
        MAX_BATCH_OPERATIONS,
        report.batch_bytes,
        report.target_record_bytes,
        MAX_RECORD_BYTES
    );
    if let Some(request_file) = &report.request_file {
        println!("request file: {request_file}");
    }
    if let Some(request_id) = &report.request_id {
        println!("request id: {request_id}");
    }
    if let Some(receipt) = &report.receipt {
        println!("receipt: {receipt}");
    }
}

fn utc_date_from_micros(micros: i64) -> String {
    let days = micros.div_euclid(86_400_000_000);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = month_index + if month_index < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_client::protocol::{
        domain::{AttributeKey, Content},
        management::{RequestFrame, ResponseFrame},
        query::{QueryRequest, decode_request},
        read_view_json,
    };
    use std::{
        collections::BTreeSet,
        fs,
        io::{Read, Write},
        os::unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        thread,
        time::Duration,
    };

    static NEXT_TEST: AtomicU64 = AtomicU64::new(0);

    fn test_id(n: u64) -> String {
        format!("{n:064x}")
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "harmion-wiki-{label}-{}-{}",
                std::process::id(),
                NEXT_TEST.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct FakePage {
        content: Content,
        token: Vec<u8>,
        created_at: i64,
        updated_at: i64,
    }

    #[derive(Clone)]
    struct PageSeed {
        id: String,
        title: String,
        aliases: Vec<String>,
        tags: Vec<String>,
        body: String,
        extra: BTreeMap<AttributeKey, AttributeValue>,
    }

    impl PageSeed {
        fn new(id: &str, title: &str, body: &str) -> Self {
            Self {
                id: id.to_owned(),
                title: title.to_owned(),
                aliases: Vec::new(),
                tags: Vec::new(),
                body: body.to_owned(),
                extra: BTreeMap::new(),
            }
        }

        fn attr(mut self, namespace: &str, key: &str, value: AttributeValue) -> Self {
            self.extra.insert(
                AttributeKey {
                    namespace: namespace.to_owned(),
                    key: key.to_owned(),
                },
                value,
            );
            self
        }
    }

    #[derive(Clone)]
    struct FakeState {
        pages: BTreeMap<String, FakePage>,
        receipts: BTreeMap<[u8; 32], (Vec<u8>, Json)>,
        next_token: u64,
        next_update: u64,
        inject_conflict: Option<String>,
    }

    impl FakeState {
        fn new(seeds: Vec<PageSeed>) -> Self {
            let mut state = Self {
                pages: BTreeMap::new(),
                receipts: BTreeMap::new(),
                next_token: 1,
                next_update: 1,
                inject_conflict: None,
            };
            for seed in seeds {
                let ContentId(id_bytes) = ContentId(unhex::<32>(&seed.id).unwrap());
                let mut attributes = BTreeMap::new();
                let mut insert = |namespace: &str, key: &str, value: AttributeValue| {
                    attributes.insert(
                        AttributeKey {
                            namespace: namespace.to_owned(),
                            key: key.to_owned(),
                        },
                        value,
                    );
                };
                insert("wiki", "type", AttributeValue::String("page".to_owned()));
                insert("wiki", "title", AttributeValue::String(seed.title));
                insert(
                    "wiki",
                    "aliases",
                    AttributeValue::Array(
                        seed.aliases
                            .into_iter()
                            .map(AttributeValue::String)
                            .collect(),
                    ),
                );
                insert(
                    "wiki",
                    "tags",
                    AttributeValue::Array(
                        seed.tags.into_iter().map(AttributeValue::String).collect(),
                    ),
                );
                insert(
                    "wiki",
                    "created_at",
                    AttributeValue::String("2026-01-01".to_owned()),
                );
                for (key, value) in seed.extra {
                    attributes.insert(key, value);
                }
                let token = allocate_token(&mut state.next_token);
                state.pages.insert(
                    seed.id,
                    FakePage {
                        content: Content {
                            id: ContentId(id_bytes),
                            body: seed.body,
                            attributes,
                            kinds: BTreeSet::from(["wiki".to_owned()]),
                        },
                        token,
                        created_at: 1_767_225_600_000_000,
                        updated_at: 1_767_225_600_000_000,
                    },
                );
            }
            state
        }

        fn query(&self, body: &[u8]) -> std::result::Result<Json, String> {
            let request = decode_request(body).map_err(|_| "invalid_request".to_owned())?;
            let (offset, limit) = match request {
                QueryRequest::Start { limit, .. } => (0usize, limit as usize),
                QueryRequest::Next { cursor, limit } => {
                    let mut bytes = [0u8; 8];
                    bytes.copy_from_slice(&cursor.0[..8]);
                    (u64::from_be_bytes(bytes) as usize, limit as usize)
                }
            };
            let mut pages: Vec<&FakePage> = self.pages.values().collect();
            pages.sort_by_key(|left| left.content.id.0);
            let end = offset.saturating_add(limit).min(pages.len());
            let items: Vec<Json> = pages
                .get(offset..end)
                .unwrap_or(&[])
                .iter()
                .map(|page| {
                    read_view_json(
                        &ReadView {
                            content: page.content.clone(),
                            edit_token: EditToken(page.token.clone()),
                            created_at: page.created_at,
                            updated_at: page.updated_at,
                            body_update_id: None,
                            conflicts: BTreeSet::new(),
                            deletion_conflict: false,
                        },
                        true,
                    )
                })
                .collect();
            let next = (end < pages.len()).then(|| {
                let mut cursor = [0u8; 32];
                cursor[..8].copy_from_slice(&(end as u64).to_be_bytes());
                hex(&cursor)
            });
            Ok(json!({"items": items, "next": next}))
        }

        fn save_batch(&mut self, raw: &[u8]) -> std::result::Result<Json, String> {
            let batch = decode_save_batch(raw).map_err(|_| "invalid_request".to_owned())?;
            if let Some((stored, response)) = self.receipts.get(&batch.request_id.0) {
                if stored == raw {
                    return Ok(response.clone());
                }
                return Err("request_id_reuse".to_owned());
            }

            if let Some(id) = self.inject_conflict.take() {
                let token = allocate_token(&mut self.next_token);
                if let Some(page) = self.pages.get_mut(&id) {
                    page.content.body.push_str("\n\nconcurrent edit");
                    page.token = token;
                    page.updated_at += 1;
                }
            }

            let mut pages = self.pages.clone();
            let mut token_seq = self.next_token;
            let mut update_seq = self.next_update;
            let mut results = Vec::new();
            for operation in &batch.operations {
                let id = hex(&operation.content_id.0);
                match &operation.command {
                    Command::Edit { token, fields } => {
                        let page = pages.get_mut(&id).ok_or_else(|| "not_found".to_owned())?;
                        if page.token != token.0 {
                            return Err("batch_conflict".to_owned());
                        }
                        apply_fields(page, fields)?;
                        page.token = allocate_token(&mut token_seq);
                        page.updated_at += 1;
                        results.push(json!({
                            "update_id": hex(&allocate_update(&mut update_seq)),
                            "edit_token": hex(&page.token),
                        }));
                    }
                    Command::Delete { token } => {
                        let page = pages.get(&id).ok_or_else(|| "not_found".to_owned())?;
                        if page.token != token.0 {
                            return Err("batch_conflict".to_owned());
                        }
                        pages.remove(&id);
                        results.push(json!({
                            "update_id": hex(&allocate_update(&mut update_seq)),
                            "edit_token": hex(&allocate_token(&mut token_seq)),
                        }));
                    }
                    _ => return Err("invalid_request".to_owned()),
                }
            }
            self.pages = pages;
            self.next_token = token_seq;
            self.next_update = update_seq;
            let response = json!({"saved": true, "results": results});
            self.receipts
                .insert(batch.request_id.0, (raw.to_vec(), response.clone()));
            Ok(response)
        }
    }

    fn allocate_token(sequence: &mut u64) -> Vec<u8> {
        let value = *sequence;
        *sequence += 1;
        let mut token = vec![0u8; 32];
        token[..8].copy_from_slice(&value.to_be_bytes());
        token
    }

    fn allocate_update(sequence: &mut u64) -> [u8; 32] {
        let value = *sequence;
        *sequence += 1;
        let mut update = [0u8; 32];
        update[..8].copy_from_slice(&value.to_be_bytes());
        update
    }

    fn apply_fields(
        page: &mut FakePage,
        fields: &BTreeMap<Field, Value>,
    ) -> std::result::Result<(), String> {
        for (field, value) in fields {
            match (field, value) {
                (Field::Body, Value::Body(body)) => page.content.body = body.clone(),
                (Field::Attribute { namespace, key }, Value::Attribute(value)) => {
                    page.content.attributes.insert(
                        AttributeKey {
                            namespace: namespace.clone(),
                            key: key.clone(),
                        },
                        value.clone(),
                    );
                }
                (Field::Attribute { namespace, key }, Value::Absent) => {
                    page.content.attributes.remove(&AttributeKey {
                        namespace: namespace.clone(),
                        key: key.clone(),
                    });
                }
                (Field::Kind(kind), Value::Kind(true)) => {
                    page.content.kinds.insert(kind.clone());
                }
                (Field::Kind(kind), Value::Kind(false)) => {
                    page.content.kinds.remove(kind);
                }
                _ => return Err("invalid_request".to_owned()),
            }
        }
        Ok(())
    }

    struct FakeNode {
        state: Arc<Mutex<FakeState>>,
        socket: PathBuf,
        stop: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl FakeNode {
        fn start(dir: &TestDir, seeds: Vec<PageSeed>) -> Self {
            let socket = dir.path().join("node.sock");
            let _ = fs::remove_file(&socket);
            let listener = UnixListener::bind(&socket).unwrap();
            let state = Arc::new(Mutex::new(FakeState::new(seeds)));
            let stop = Arc::new(AtomicBool::new(false));
            let thread_state = Arc::clone(&state);
            let thread_stop = Arc::clone(&stop);
            let thread = thread::spawn(move || serve(listener, thread_state, thread_stop));
            Self {
                state,
                socket,
                stop,
                thread: Some(thread),
            }
        }

        fn client(&self) -> ManagementClient {
            ManagementClient::unix(&self.socket)
        }

        fn pages(&self) -> BTreeMap<String, FakePage> {
            self.state.lock().unwrap().pages.clone()
        }
    }

    impl Drop for FakeNode {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            let _ = fs::remove_file(&self.socket);
        }
    }

    fn serve(listener: UnixListener, state: Arc<Mutex<FakeState>>, stop: Arc<AtomicBool>) {
        listener.set_nonblocking(true).unwrap();
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_millis(100)))
                        .unwrap();
                    serve_connection(stream, &state, &stop);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    }

    fn serve_connection(
        mut stream: UnixStream,
        state: &Arc<Mutex<FakeState>>,
        stop: &Arc<AtomicBool>,
    ) {
        while !stop.load(Ordering::Relaxed) {
            let mut length = [0u8; 4];
            match stream.read_exact(&mut length) {
                Ok(()) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
            let length = u32::from_be_bytes(length) as usize;
            if length == 0 || length > 16 * 1024 * 1024 {
                break;
            }
            let mut bytes = vec![0u8; length];
            if stream.read_exact(&mut bytes).is_err() {
                break;
            }
            let frame: RequestFrame = match serde_json::from_slice(&bytes) {
                Ok(frame) => frame,
                Err(_) => break,
            };
            let response = match handle_request(state, &frame) {
                Ok(body) => ResponseFrame::done(frame.id, body),
                Err(code) => ResponseFrame::error(frame.id, code, None),
            };
            let encoded = serde_json::to_vec(&response).unwrap();
            if stream
                .write_all(&(encoded.len() as u32).to_be_bytes())
                .is_err()
                || stream.write_all(&encoded).is_err()
                || stream.flush().is_err()
            {
                break;
            }
        }
    }

    fn handle_request(
        state: &Arc<Mutex<FakeState>>,
        frame: &RequestFrame,
    ) -> std::result::Result<Json, String> {
        let body = frame
            .decode_body()
            .map_err(|_| "invalid_request".to_owned())?;
        match frame.op.as_str() {
            "query" => state.lock().unwrap().query(&body),
            "save-batch" => state.lock().unwrap().save_batch(&body),
            _ => Err("invalid_request".to_owned()),
        }
    }

    fn attr_value<'a>(
        page: &'a FakePage,
        namespace: &str,
        key: &str,
    ) -> Option<&'a AttributeValue> {
        page.content.attributes.get(&AttributeKey {
            namespace: namespace.to_owned(),
            key: key.to_owned(),
        })
    }

    fn attr_string(page: &FakePage, namespace: &str, key: &str) -> Option<String> {
        match attr_value(page, namespace, key) {
            Some(AttributeValue::String(value)) => Some(value.clone()),
            _ => None,
        }
    }

    fn list_values(page: &FakePage, namespace: &str, key: &str) -> Vec<String> {
        match attr_value(page, namespace, key) {
            Some(AttributeValue::Array(items)) => items
                .iter()
                .filter_map(|value| match value {
                    AttributeValue::String(value) => Some(value.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn full_merge_seeds(target: &str, source: &str, other: &str) -> Vec<PageSeed> {
        let mut a = PageSeed::new(
            target,
            "Obsidian",
            &format!("target [[id:{source}]] [[Obsidian]]"),
        );
        a.aliases = vec!["Target Alias".to_owned()];
        a.tags = vec!["target-tag".to_owned()];
        a = a.attr(
            "user",
            "target-only",
            AttributeValue::String("target".to_owned()),
        );
        let mut b = PageSeed::new(
            source,
            "Obsidian",
            &format!("source [[id:{source}]] [[Obsidian]] ![[id:{source}]]"),
        );
        b.aliases = vec!["Source Alias".to_owned()];
        b.tags = vec!["source-tag".to_owned()];
        b = b
            .attr(
                "wiki",
                "template",
                AttributeValue::String(source.to_owned()),
            )
            .attr(
                "user",
                "source-only",
                AttributeValue::String("source".to_owned()),
            );
        let c = PageSeed::new(
            other,
            "Other",
            &format!("[[id:{source}]] ![[id:{source}]] [[Obsidian]]"),
        )
        .attr(
            "wiki",
            "template",
            AttributeValue::String(source.to_owned()),
        );
        vec![a, b, c]
    }

    #[test]
    fn encoded_batch_length_matches_the_real_encoder() {
        let batch = SaveBatch {
            request_id: RequestId([7; 32]),
            operations: vec![
                BatchOperation {
                    content_id: ContentId(unhex::<32>(&test_id(1)).unwrap()),
                    command: Command::Edit {
                        token: EditToken(vec![1; 32]),
                        fields: BTreeMap::from([(Field::Body, Value::Body("new body".to_owned()))]),
                    },
                },
                BatchOperation {
                    content_id: ContentId(unhex::<32>(&test_id(2)).unwrap()),
                    command: Command::Delete {
                        token: EditToken(vec![2; 32]),
                    },
                },
            ],
        };
        assert_eq!(
            encoded_batch_len(&batch).unwrap(),
            encode_save_batch(&batch).unwrap().len()
        );
    }

    #[tokio::test]
    async fn dry_run_execute_and_replay_merge_through_a_temporary_node() {
        let dir = TestDir::new("merge");
        let target = test_id(1);
        let source = test_id(2);
        let other = test_id(3);
        let node = FakeNode::start(&dir, full_merge_seeds(&target, &source, &other));
        let client = node.client();
        let before = node.pages();

        merge(&client, &source, &target, true, None, None, false)
            .await
            .unwrap();
        assert_eq!(node.pages(), before, "dry-run must not change the node");

        let request_file = dir.path().join("merge.req");
        let request_file_string = request_file.to_str().unwrap().to_owned();
        merge(
            &client,
            &source,
            &target,
            false,
            Some(&request_file_string),
            None,
            false,
        )
        .await
        .unwrap();

        let after = node.pages();
        assert!(!after.contains_key(&source));
        assert!(after.contains_key(&target));
        assert!(after.contains_key(&other));
        let target_page = after.get(&target).unwrap();
        assert_eq!(
            target_page.content.body,
            format!(
                "target [[id:{target}]] [[Obsidian]]\n\n---\n\nsource [[id:{target}]] [[Obsidian]] ![[id:{target}]]"
            )
        );
        assert_eq!(
            list_values(target_page, "wiki", "aliases"),
            ["Target Alias", "Source Alias"]
        );
        assert_eq!(
            list_values(target_page, "wiki", "tags"),
            ["target-tag", "source-tag"]
        );
        assert_eq!(
            attr_string(target_page, "wiki", "template"),
            Some(target.clone())
        );
        assert_eq!(
            attr_string(target_page, "user", "target-only"),
            Some("target".to_owned())
        );
        assert_eq!(
            attr_string(target_page, "user", "source-only"),
            Some("source".to_owned())
        );
        let other_page = after.get(&other).unwrap();
        assert_eq!(
            other_page.content.body,
            format!("[[id:{target}]] ![[id:{target}]] [[Obsidian]]")
        );
        assert_eq!(
            attr_string(other_page, "wiki", "template"),
            Some(target.clone())
        );
        assert_eq!(
            fs::metadata(&request_file).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let loaded = load_contents(&client).await.unwrap();
        let pages = pages_in(&loaded);
        let references = reference_counts(&pages);
        assert_eq!(references.get(&target), Some(&1));

        let snapshot = node.pages();
        let stored_batch = fs::read(&request_file).unwrap();
        merge(
            &client,
            &source,
            &target,
            false,
            Some(&request_file_string),
            None,
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            node.pages(),
            snapshot,
            "a replayed batch must be idempotent"
        );
        assert_eq!(fs::read(&request_file).unwrap(), stored_batch);
    }

    #[tokio::test]
    async fn conflicting_edit_rejects_the_whole_batch_without_partial_updates() {
        let dir = TestDir::new("conflict");
        let target = test_id(1);
        let source = test_id(2);
        let other = test_id(3);
        let node = FakeNode::start(&dir, full_merge_seeds(&target, &source, &other));
        let client = node.client();
        let before = node.pages();
        node.state.lock().unwrap().inject_conflict = Some(source.clone());
        let request_file = dir.path().join("conflict.req");
        let request_file_string = request_file.to_str().unwrap().to_owned();

        let error = merge(
            &client,
            &source,
            &target,
            false,
            Some(&request_file_string),
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("batch_conflict"), "{error}");

        let after = node.pages();
        assert_eq!(
            after.get(&target).unwrap().content.body,
            before.get(&target).unwrap().content.body
        );
        assert_eq!(
            after.get(&other).unwrap().content.body,
            before.get(&other).unwrap().content.body
        );
        assert!(
            after
                .get(&source)
                .unwrap()
                .content
                .body
                .contains("concurrent edit"),
            "the concurrent edit itself remains"
        );
        assert!(
            request_file.exists(),
            "the persisted request is kept for retry"
        );
    }

    #[tokio::test]
    async fn pre_rejects_invalid_merges_without_changes_or_request_files() {
        let dir = TestDir::new("reject");
        let a = test_id(1);
        let b = test_id(2);
        let c = test_id(3);
        let d = test_id(4);
        let seeds = vec![
            PageSeed::new(&a, "One", "a"),
            PageSeed::new(&b, "Two", "b"),
            PageSeed::new(&c, "Conflict", "c").attr(
                "user",
                "value",
                AttributeValue::String("target".to_owned()),
            ),
            PageSeed::new(&d, "Conflict", "d").attr(
                "user",
                "value",
                AttributeValue::String("source".to_owned()),
            ),
        ];
        let node = FakeNode::start(&dir, seeds);
        let client = node.client();
        let before = node.pages();

        for (source, target) in [(&b, &a), (&a, &a), (&d, &c)] {
            let error = merge(&client, source, target, true, None, None, false)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("blocked"), "{error}");
            assert_eq!(node.pages(), before);
        }

        let request_file = dir.path().join("blocked.req");
        let error = merge(
            &client,
            &d,
            &c,
            false,
            Some(request_file.to_str().unwrap()),
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("blocked"), "{error}");
        assert!(!request_file.exists());

        // --prefer source resolves the attribute conflict in the plan and in
        // the actual batch.
        merge(
            &client,
            &d,
            &c,
            false,
            Some(request_file.to_str().unwrap()),
            Some(MergePrefer::Source),
            false,
        )
        .await
        .unwrap();
        let resolved = node.pages();
        assert_eq!(
            attr_string(resolved.get(&c).unwrap(), "user", "value"),
            Some("source".to_owned())
        );
        assert!(!resolved.contains_key(&d));
    }

    #[tokio::test]
    async fn pre_rejects_a_batch_over_the_operation_limit() {
        let dir = TestDir::new("limit");
        let target = test_id(1);
        let source = test_id(2);
        let mut seeds = vec![
            PageSeed::new(&target, "Dup", "target"),
            PageSeed::new(&source, "Dup", "source"),
        ];
        for index in 0..127u64 {
            seeds.push(PageSeed::new(
                &test_id(100 + index),
                &format!("Page {index}"),
                &format!("[[id:{source}]]"),
            ));
        }
        let node = FakeNode::start(&dir, seeds);
        let client = node.client();
        let request_file = dir.path().join("limit.req");
        let error = merge(
            &client,
            &source,
            &target,
            false,
            Some(request_file.to_str().unwrap()),
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("blocked"), "{error}");
        assert!(!request_file.exists());
    }

    #[tokio::test]
    async fn pre_rejects_an_oversized_merged_record() {
        let dir = TestDir::new("record-limit");
        let target = test_id(1);
        let source = test_id(2);
        let node = FakeNode::start(
            &dir,
            vec![
                PageSeed::new(&target, "Dup", &"a".repeat(MAX_RECORD_BYTES)),
                PageSeed::new(&source, "Dup", "source"),
            ],
        );
        let client = node.client();
        let error = merge(&client, &source, &target, true, None, None, false)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("blocked"), "{error}");
    }

    #[tokio::test]
    async fn pre_rejects_a_batch_over_the_byte_limit() {
        let dir = TestDir::new("batch-limit");
        let target = test_id(1);
        let source = test_id(2);
        let mut seeds = vec![
            PageSeed::new(&target, "Dup", "target"),
            PageSeed::new(&source, "Dup", "source"),
        ];
        for index in 0..120u64 {
            seeds.push(PageSeed::new(
                &test_id(100 + index),
                &format!("Page {index}"),
                &format!("[[id:{source}]] {}", "x".repeat(10_000)),
            ));
        }
        let node = FakeNode::start(&dir, seeds);
        let client = node.client();
        let error = merge(&client, &source, &target, true, None, None, false)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("blocked"), "{error}");
    }

    #[tokio::test]
    async fn duplicates_walks_query_pages_and_changes_nothing() {
        let dir = TestDir::new("duplicates");
        let mut seeds = vec![
            PageSeed::new(&test_id(1), "Dup", "first"),
            PageSeed::new(&test_id(2), "Dup", "second"),
        ];
        for index in 0..38u64 {
            seeds.push(PageSeed::new(
                &test_id(100 + index),
                &format!("Unique {index}"),
                "body",
            ));
        }
        let node = FakeNode::start(&dir, seeds);
        let client = node.client();
        let before = node.pages();
        duplicates(&client, true, true).await.unwrap();
        assert_eq!(node.pages(), before);
        let loaded = load_contents(&client).await.unwrap();
        assert_eq!(loaded.len(), 40);
    }
}
