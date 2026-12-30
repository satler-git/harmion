//! Interpreter v2 provider catalog and `input_schema` introspection.
//!
//! Provider names, titles, descriptions, reads, examples and input schemas
//! come from `wiki-server`'s `interpreter-list` / `interpreter-describe`
//! local RPCs. Nothing here hardcodes a provider list.

use std::collections::BTreeSet;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderExample {
    pub summary: String,
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderInfo {
    pub provider_id: Option<String>,
    pub owner_app_id: Option<String>,
    pub owner_app_name: Option<String>,
    pub name: String,
    pub contract_version: Option<u32>,
    pub title: String,
    pub description: String,
    pub reads: Vec<String>,
    pub manifest_digest: Option<String>,
    pub status: String,
    pub connected: bool,
    pub max_concurrency: Option<u32>,
    pub input_schema: Option<Value>,
    pub output_schema: Option<Value>,
    pub examples: Vec<ProviderExample>,
    pub runtime: Option<Value>,
    pub approved_at: Option<String>,
}

impl ProviderInfo {
    /// Only `approved` registrations can be called. `interpreter-list` also
    /// returns the caller's own `pending` / `revoked` / `unregistered` /
    /// `superseded` history, which must not be offered as usable Providers.
    pub fn is_approved(&self) -> bool {
        self.status == "approved"
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let name = object.get("name")?.as_str()?.trim();
        if name.is_empty() {
            return None;
        }
        let title = object
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.is_empty())
            .unwrap_or(name)
            .to_owned();
        let description = object
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let reads = object
            .get("reads")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let examples = object
            .get("examples")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let summary = item.get("summary").and_then(Value::as_str)?;
                        let input = item.get("input").cloned().unwrap_or(Value::Null);
                        Some(ProviderExample {
                            summary: summary.to_owned(),
                            input,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            provider_id: object
                .get("provider_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            owner_app_id: object
                .get("owner_app_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            owner_app_name: object
                .get("owner_app_name")
                .and_then(Value::as_str)
                .map(str::to_owned),
            name: name.to_owned(),
            contract_version: object
                .get("contract_version")
                .and_then(Value::as_u64)
                .and_then(|version| u32::try_from(version).ok()),
            title,
            description,
            reads,
            manifest_digest: object
                .get("manifest_digest")
                .and_then(Value::as_str)
                .map(str::to_owned),
            status: object
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("approved")
                .to_owned(),
            connected: object
                .get("connected")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            max_concurrency: object
                .get("max_concurrency")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok()),
            input_schema: object
                .get("input_schema")
                .filter(|schema| schema.is_object())
                .cloned(),
            output_schema: object
                .get("output_schema")
                .filter(|schema| schema.is_object())
                .cloned(),
            examples,
            runtime: object
                .get("runtime")
                .filter(|value| !value.is_null())
                .cloned(),
            approved_at: object
                .get("approved_at")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    pub fn input_schema(&self) -> InputSchema {
        self.input_schema
            .as_ref()
            .map(InputSchema::from_schema)
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderCatalog {
    pub watch_epoch: String,
    pub sequence: String,
    pub providers: Vec<ProviderInfo>,
}

impl ProviderCatalog {
    pub fn from_list_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "interpreter-list result is not an object".to_owned())?;
        let providers = object
            .get("providers")
            .and_then(Value::as_array)
            .ok_or_else(|| "interpreter-list result has no providers array".to_owned())?;
        let mut parsed = providers
            .iter()
            .filter_map(ProviderInfo::from_value)
            .collect::<Vec<_>>();
        parsed.sort_by(|left, right| left.name.cmp(&right.name));
        let sequence = match object.get("sequence") {
            Some(Value::String(sequence)) => sequence.clone(),
            Some(Value::Number(sequence)) => sequence.to_string(),
            _ => "0".to_owned(),
        };
        Ok(Self {
            watch_epoch: object
                .get("watch_epoch")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            sequence,
            providers: parsed,
        })
    }

    pub fn find(&self, name: &str) -> Option<&ProviderInfo> {
        self.providers
            .iter()
            .find(|provider| provider.name == name && provider.is_approved())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaProperty {
    pub name: String,
    pub types: Vec<String>,
    pub description: Option<String>,
    pub required: bool,
    pub default: Option<Value>,
    pub enum_values: Option<Vec<Value>>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
}

impl SchemaProperty {
    pub fn type_label(&self) -> String {
        if self.types.is_empty() {
            "any".to_owned()
        } else {
            self.types.join(" | ")
        }
    }

    pub fn signature_label(&self) -> String {
        let optional = if self.required { "" } else { "?" };
        format!("{}{}: {}", self.name, optional, self.type_label())
    }

    pub fn default_label(&self) -> Option<String> {
        self.default
            .as_ref()
            .map(|value| serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()))
    }

    pub fn enum_labels(&self) -> Vec<String> {
        self.enum_values
            .as_ref()
            .map(|values| {
                values
                    .iter()
                    .map(|value| serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn detail_label(&self) -> String {
        let mut parts = vec![
            self.type_label(),
            if self.required {
                "required".to_owned()
            } else {
                "optional".to_owned()
            },
        ];
        if let Some(default) = self.default_label() {
            parts.push(format!("default {default}"));
        }
        if let Some(enum_values) = &self.enum_values {
            let values = enum_values
                .iter()
                .map(|value| serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("enum {values}"));
        }
        parts.join(" · ")
    }

    pub fn documentation(&self) -> String {
        let mut lines = Vec::new();
        if let Some(description) = &self.description {
            lines.push(description.clone());
            lines.push(String::new());
        }
        lines.push(format!("- type: `{}`", self.type_label()));
        lines.push(format!(
            "- required: `{}`",
            if self.required { "true" } else { "false" }
        ));
        if let Some(default) = self.default_label() {
            lines.push(format!("- default: `{default}`"));
        }
        if let Some(enum_values) = &self.enum_values {
            let values = enum_values
                .iter()
                .map(|value| serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("- enum: {values}"));
        }
        if let Some(minimum) = self.minimum {
            lines.push(format!("- minimum: `{minimum}`"));
        }
        if let Some(maximum) = self.maximum {
            lines.push(format!("- maximum: `{maximum}`"));
        }
        lines.join("\n")
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputSchema {
    pub properties: Vec<SchemaProperty>,
    pub additional_properties: Option<bool>,
}

impl InputSchema {
    pub fn from_schema(schema: &Value) -> Self {
        let required = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>()
            })
            .unwrap_or_default();
        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .map(|(name, property)| {
                        let types = match property.get("type") {
                            Some(Value::String(kind)) => vec![kind.clone()],
                            Some(Value::Array(kinds)) => kinds
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect(),
                            _ => Vec::new(),
                        };
                        let enum_values = property.get("enum").and_then(Value::as_array).cloned();
                        SchemaProperty {
                            name: name.clone(),
                            types,
                            description: property
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            required: required.contains(name),
                            default: property.get("default").cloned(),
                            enum_values,
                            minimum: property.get("minimum").and_then(Value::as_f64),
                            maximum: property.get("maximum").and_then(Value::as_f64),
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Self {
            properties,
            additional_properties: schema.get("additionalProperties").and_then(Value::as_bool),
        }
    }

    pub fn property(&self, name: &str) -> Option<&SchemaProperty> {
        self.properties
            .iter()
            .find(|property| property.name == name)
    }
}

/// Fence presets supported by the authoring UI. These mirror the presets
/// resolved by `wiki-core` and the examples in the requirements.
pub const PRESETS: &[(&str, &str)] = &[
    ("ledger", "language `ledger`; kind `ledger`"),
    ("hledger", "language `ledger`; kinds `ledger`, `free`"),
    ("rust", "language `rust`; no extra kind"),
];

/// Kinds offered in the `preset|kinds` position. Kinds discovered on the
/// server are merged in by completion.
pub const KINDS: &[&str] = &["code", "free", "ledger", "note"];
