//! Markdown hover bodies for pages, snippets and providers.

use harmion_wiki_core::FenceSpec;

use crate::providers::ProviderInfo;
use crate::server::ContentSummary;

pub fn summary_markdown(summary: &ContentSummary) -> String {
    let mut lines = Vec::new();
    lines.push(format!("### {}", summary.title));
    lines.push(String::new());
    lines.push(format!("- **type** `{}`", summary.content_type));
    lines.push(format!("- **id** `{}`", summary.id));
    if let Some(format) = &summary.format {
        lines.push(format!("- **format** `{format}`"));
    }
    if let Some(language) = &summary.language {
        lines.push(format!("- **language** `{language}`"));
    }
    if !summary.kinds.is_empty() {
        lines.push(format!("- **kinds** {}", kinds_list(&summary.kinds)));
    }
    if !summary.excerpt.is_empty() {
        lines.push(String::new());
        lines.push(format!("> {}", summary.excerpt.replace('\n', " ")));
    }
    lines.join("\n")
}

pub fn fence_markdown(spec: &FenceSpec, summary: Option<&ContentSummary>) -> String {
    let mut lines = Vec::new();
    if let Some(summary) = summary {
        lines.push(format!("### {}", summary.title));
        lines.push(String::new());
        lines.push(format!("- **snippet** `{}`", summary.id));
        if let Some(format) = &summary.format {
            lines.push(format!("- **format** `{format}`"));
        }
        if let Some(language) = &summary.language {
            lines.push(format!("- **language** `{language}`"));
        }
        if !summary.kinds.is_empty() {
            lines.push(format!("- **kinds** {}", kinds_list(&summary.kinds)));
        }
        if !summary.excerpt.is_empty() {
            lines.push(String::new());
            lines.push(format!("> {}", summary.excerpt.replace('\n', " ")));
        }
        lines.push(String::new());
    } else {
        let info = if spec.kinds.is_empty() {
            spec.preset.clone()
        } else {
            format!("{}|{}", spec.preset, spec.kinds.join(","))
        };
        lines.push(format!("### `!```{info}`"));
        lines.push(String::new());
    }

    lines.push(format!("- **preset** `{}`", spec.preset));
    lines.push(format!("- **language** `{}`", spec.language));
    if !spec.kinds.is_empty() {
        lines.push(format!("- **kinds** {}", kinds_list(&spec.kinds)));
    }
    match &spec.id {
        Some(id) => lines.push(format!("- **canonical id** `{id}`")),
        None => lines.push(
            "- Saving this fence creates a snippet and rewrites it to `preset|kinds||id`."
                .to_owned(),
        ),
    }
    lines.join("\n")
}

pub fn provider_markdown(provider: &ProviderInfo) -> String {
    let mut lines = vec![format!("### `{}`", provider.name), String::new()];
    if !provider.title.is_empty() {
        lines.push(format!("**{}**", provider.title));
        lines.push(String::new());
    }
    if !provider.description.is_empty() {
        lines.push(provider.description.clone());
        lines.push(String::new());
    }
    lines.push(format!("- **connected** `{}`", provider.connected));
    if !provider.reads.is_empty() {
        lines.push(format!("- **reads** {}", kinds_list(&provider.reads)));
    }
    if let Some(owner) = provider
        .owner_app_name
        .as_deref()
        .or(provider.owner_app_id.as_deref())
    {
        lines.push(format!("- **owner** `{owner}`"));
    }
    lines.push(String::new());
    lines.push("**Input**".to_owned());
    match &provider.input_schema {
        Some(schema_value) => {
            let schema = crate::providers::InputSchema::from_schema(schema_value);
            if schema.properties.is_empty() {
                lines.push("- No input arguments.".to_owned());
            } else {
                for property in &schema.properties {
                    lines.push(format!("- {}", property_hover_line(property)));
                }
            }
        }
        None => lines.push("- Input schema unavailable.".to_owned()),
    }
    if !provider.examples.is_empty() {
        lines.push(String::new());
        lines.push("**Examples**".to_owned());
        for example in &provider.examples {
            let input = serde_json::to_string(&example.input).unwrap_or_else(|_| "null".to_owned());
            lines.push(format!("- {} — `{}`", example.summary, input));
        }
    }
    lines.join("\n")
}

fn property_hover_line(property: &crate::providers::SchemaProperty) -> String {
    let mut line = format!(
        "`{}` ({}, {})",
        property.name,
        property.type_label(),
        if property.required {
            "required"
        } else {
            "optional"
        }
    );
    if let Some(default) = property.default_label() {
        line.push_str(&format!(", default `{default}`"));
    }
    if let Some(enum_values) = &property.enum_values {
        let values = enum_values
            .iter()
            .map(|value| serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()))
            .collect::<Vec<_>>()
            .join(", ");
        line.push_str(&format!(", enum {values}"));
    }
    if let Some(description) = &property.description {
        line.push_str(&format!(" — {description}"));
    }
    line
}

fn kinds_list(kinds: &[String]) -> String {
    kinds
        .iter()
        .map(|kind| format!("`{kind}`"))
        .collect::<Vec<_>>()
        .join(", ")
}
