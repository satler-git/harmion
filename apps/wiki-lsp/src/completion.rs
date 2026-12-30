//! Context-aware completion for wiki links, interpreter calls and `!` fences.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::args;
use crate::protocol::{
    COMPLETION_ENUM_MEMBER, COMPLETION_FUNCTION, COMPLETION_KEYWORD, COMPLETION_PROPERTY,
    COMPLETION_REFERENCE, CompletionItem, Position,
};
use crate::providers::{self, ProviderCatalog, ProviderInfo, SchemaProperty};
use crate::server::ContentSummary;
use crate::text;

pub fn complete(
    text: &str,
    position: Position,
    index: &[ContentSummary],
    catalog: &ProviderCatalog,
) -> Vec<CompletionItem> {
    let byte = text::offset_at(text, position);

    if let Some(link) = text::pending_link_at(text, byte) {
        if link.in_label {
            // The label side is free text.
            return Vec::new();
        }
        return title_items(&link.typed, index);
    }

    if let Some(pending) = text::pending_interpreter_at(text, byte) {
        return argument_items(&pending, catalog);
    }

    if let Some(provider) = text::pending_provider_at(text, byte) {
        return provider_items(&provider.typed, catalog);
    }

    if let Some(fence) = text::pending_fence_at(text, byte) {
        return match fence {
            text::PendingFence::Preset { typed } => preset_items(&typed),
            text::PendingFence::Kind { typed, preset } => {
                let _ = preset;
                kind_items(&typed, index)
            }
        };
    }

    Vec::new()
}

fn matches(prefix: &str, value: &str) -> bool {
    prefix.is_empty() || value.to_lowercase().starts_with(&prefix.to_lowercase())
}

fn title_items(typed: &str, index: &[ContentSummary]) -> Vec<CompletionItem> {
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    for content in index {
        if !matches(typed, &content.title) || !seen.insert(content.title.clone()) {
            continue;
        }
        let mut detail = content.content_type.clone();
        if let Some(language) = &content.language {
            detail.push_str(&format!(" · {language}"));
        }
        detail.push_str(&format!(" · {}", content.id));
        items.push(CompletionItem {
            label: content.title.clone(),
            kind: COMPLETION_REFERENCE,
            detail,
            documentation: None,
            insert_text: content.title.clone(),
        });
    }
    items.sort_by(|left, right| left.label.cmp(&right.label));
    items
}

fn provider_items(typed: &str, catalog: &ProviderCatalog) -> Vec<CompletionItem> {
    catalog
        .providers
        .iter()
        .filter(|provider| provider.is_approved() && matches(typed, &provider.name))
        .map(|provider| CompletionItem {
            label: provider.name.clone(),
            kind: COMPLETION_FUNCTION,
            detail: provider_detail(provider),
            documentation: Some(provider_documentation(provider)),
            insert_text: provider.name.clone(),
        })
        .collect()
}

fn provider_detail(provider: &ProviderInfo) -> String {
    let state = if provider.connected {
        "connected"
    } else {
        "disconnected"
    };
    format!("{} · {state}", provider.title)
}

fn provider_documentation(provider: &ProviderInfo) -> String {
    let mut lines = Vec::new();
    if !provider.description.is_empty() {
        lines.push(provider.description.clone());
    }
    lines.push(format!("- connected: `{}`", provider.connected));
    if !provider.reads.is_empty() {
        lines.push(format!(
            "- reads: {}",
            provider
                .reads
                .iter()
                .map(|kind| format!("`{kind}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for example in provider.examples.iter().take(2) {
        let input = serde_json::to_string(&example.input).unwrap_or_else(|_| "null".to_owned());
        lines.push(format!(
            "- example: {} — `{}`",
            example.summary,
            truncate(&input, 120)
        ));
    }
    lines.join("\n")
}

fn argument_items(
    pending: &text::PendingInterpreter,
    catalog: &ProviderCatalog,
) -> Vec<CompletionItem> {
    let Some(provider) = catalog.find(&pending.provider) else {
        return Vec::new();
    };
    let schema = provider.input_schema();
    if schema.properties.is_empty() {
        return Vec::new();
    }
    let current = args::current_argument(&pending.args);
    if let Some(value_prefix) = &current.value_prefix {
        let Some(property) = schema.property(&current.key_prefix) else {
            return Vec::new();
        };
        return value_items(property, value_prefix);
    }

    let used = current
        .used_keys
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let mut items = schema
        .properties
        .iter()
        .filter(|property| !used.contains(property.name.as_str()))
        .filter(|property| matches(&current.key_prefix, &property.name))
        .map(|property| CompletionItem {
            label: property.name.clone(),
            kind: COMPLETION_PROPERTY,
            detail: property.detail_label(),
            documentation: Some(property.documentation()),
            insert_text: property.name.clone(),
        })
        .collect::<Vec<_>>();
    items.sort_by(|left, right| {
        let left_required = schema
            .property(&left.label)
            .is_some_and(|property| property.required);
        let right_required = schema
            .property(&right.label)
            .is_some_and(|property| property.required);
        right_required
            .cmp(&left_required)
            .then_with(|| left.label.cmp(&right.label))
    });
    items
}

fn value_items(property: &SchemaProperty, prefix: &str) -> Vec<CompletionItem> {
    let prefix = prefix.trim_start_matches('"');
    let mut items = Vec::new();
    if let Some(values) = &property.enum_values {
        for value in values {
            let label = match value {
                Value::String(text) => text.clone(),
                other => serde_json::to_string(other).unwrap_or_else(|_| "null".to_owned()),
            };
            if !matches(prefix, &label) {
                continue;
            }
            items.push(CompletionItem {
                label: label.clone(),
                kind: COMPLETION_ENUM_MEMBER,
                detail: property.detail_label(),
                documentation: Some(property.documentation()),
                insert_text: label,
            });
        }
    } else if property.types.iter().any(|kind| kind == "boolean") {
        for label in ["true", "false"] {
            if matches(prefix, label) {
                items.push(CompletionItem {
                    label: label.to_owned(),
                    kind: COMPLETION_KEYWORD,
                    detail: property.detail_label(),
                    documentation: Some(property.documentation()),
                    insert_text: label.to_owned(),
                });
            }
        }
    }
    items
}

fn preset_items(typed: &str) -> Vec<CompletionItem> {
    providers::PRESETS
        .iter()
        .filter(|(preset, _)| matches(typed, preset))
        .map(|(preset, detail)| CompletionItem {
            label: (*preset).to_owned(),
            kind: COMPLETION_KEYWORD,
            detail: (*detail).to_owned(),
            documentation: None,
            insert_text: (*preset).to_owned(),
        })
        .collect()
}

fn kind_items(typed: &str, index: &[ContentSummary]) -> Vec<CompletionItem> {
    let mut kinds = BTreeSet::new();
    for kind in providers::KINDS {
        kinds.insert((*kind).to_owned());
    }
    for content in index {
        for kind in &content.kinds {
            if kind != "wiki" {
                kinds.insert(kind.clone());
            }
        }
    }

    kinds
        .into_iter()
        .filter(|kind| matches(typed, kind))
        .map(|kind| CompletionItem {
            label: kind.clone(),
            kind: COMPLETION_ENUM_MEMBER,
            detail: "Harmion kind".to_owned(),
            documentation: None,
            insert_text: kind,
        })
        .collect()
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let truncated = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}
