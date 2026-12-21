//! Standard Search (HSQ v1) request codec and JSON result shape.

use crate::{
    CodecError, hex,
    query::{Condition, MAX_QUERY_TERMS, read_condition, write_condition},
    record::{Decoder, Encoder},
    unhex,
};
use harmion_domain::ContentId;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

const MAGIC: &[u8; 4] = b"HSQ\x01";
pub const MAX_SEARCH_PAGE_ITEMS: u32 = 32;
pub const MAX_SEARCH_FIELDS: usize = 16;
pub const MAX_SEARCH_TERMS: usize = 16;
pub const MAX_SEARCH_TEXT_BYTES: usize = 1024;
pub const MAX_SEARCH_EXCERPT_CHARS: usize = 162;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SearchField {
    Body,
    Attribute { namespace: String, key: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchCursor(pub [u8; 32]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchRequest {
    Start {
        text: String,
        /// `None` uses the server default (body only). `Some([])` is invalid.
        fields: Option<Vec<SearchField>>,
        condition: Condition,
        limit: u32,
    },
    Next {
        cursor: SearchCursor,
        limit: u32,
    },
}

pub fn encode_request(request: &SearchRequest) -> Result<Vec<u8>, CodecError> {
    let mut encoder = Encoder::new();
    encoder.raw(MAGIC)?;
    match request {
        SearchRequest::Start {
            text,
            fields,
            condition,
            limit,
        } => {
            encoder.tag(0)?;
            encoder.raw(&limit.to_be_bytes())?;
            match fields {
                None => encoder.tag(0)?,
                Some(fields) => {
                    encoder.tag(1)?;
                    encoder.count(fields.len())?;
                    for field in fields {
                        match field {
                            SearchField::Body => encoder.tag(0)?,
                            SearchField::Attribute { namespace, key } => {
                                encoder.tag(1)?;
                                encoder.string(namespace)?;
                                encoder.string(key)?;
                            }
                        }
                    }
                }
            }
            let mut budget = MAX_QUERY_TERMS;
            write_condition(&mut encoder, condition, 0, &mut budget)?;
            encoder.string(text)?;
        }
        SearchRequest::Next { cursor, limit } => {
            encoder.tag(1)?;
            encoder.raw(&limit.to_be_bytes())?;
            encoder.raw(&cursor.0)?;
        }
    }
    Ok(encoder.finish())
}

pub fn decode_request(bytes: &[u8]) -> Result<SearchRequest, CodecError> {
    let mut decoder = Decoder::new(bytes)?;
    if decoder.raw(MAGIC.len())? != MAGIC {
        return Err(CodecError::BadMagic);
    }
    let tag = decoder.tag()?;
    let limit = decoder.u32()?;
    let request = match tag {
        0 => {
            let fields = match decoder.tag()? {
                0 => None,
                1 => {
                    let count = decoder.count()?;
                    let mut fields = Vec::with_capacity(count);
                    for _ in 0..count {
                        fields.push(match decoder.tag()? {
                            0 => SearchField::Body,
                            1 => SearchField::Attribute {
                                namespace: decoder.string()?,
                                key: decoder.string()?,
                            },
                            _ => return Err(CodecError::InvalidTag),
                        });
                    }
                    Some(fields)
                }
                _ => return Err(CodecError::InvalidTag),
            };
            let mut budget = MAX_QUERY_TERMS;
            let condition = read_condition(&mut decoder, 0, &mut budget)?;
            let text = decoder.string()?;
            SearchRequest::Start {
                text,
                fields,
                condition,
                limit,
            }
        }
        1 => SearchRequest::Next {
            cursor: SearchCursor(decoder.fixed()?),
            limit,
        },
        _ => return Err(CodecError::InvalidTag),
    };
    decoder.finish()?;
    // Reject a non-canonical encoding of the same value, matching record and
    // query (PD-3).
    if encode_request(&request)? != bytes {
        return Err(CodecError::NonCanonical);
    }
    Ok(request)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchItem {
    pub id: ContentId,
    pub fields: Vec<SearchItemField>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchItemField {
    pub field: SearchField,
    pub matched: bool,
    pub excerpt: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchSource {
    Node,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchCoverage {
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchSemanticState {
    Unavailable,
    Building,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPage {
    pub items: Vec<SearchItem>,
    pub next: Option<SearchCursor>,
    pub source: SearchSource,
    pub coverage: SearchCoverage,
    pub semantic: SearchSemanticState,
}

fn field_json(field: &SearchField) -> Json {
    match field {
        SearchField::Body => json!({"type": "body"}),
        SearchField::Attribute { namespace, key } => {
            json!({"type": "attribute", "namespace": namespace, "key": key})
        }
    }
}

fn field_from_json(value: &Json) -> Result<SearchField, CodecError> {
    let object = value.as_object().ok_or(CodecError::InvalidFieldValue)?;
    match object.get("type").and_then(Json::as_str) {
        Some("body") if object.len() == 1 => Ok(SearchField::Body),
        Some("attribute") if object.len() == 3 => {
            let namespace = object
                .get("namespace")
                .and_then(Json::as_str)
                .ok_or(CodecError::InvalidFieldValue)?;
            let key = object
                .get("key")
                .and_then(Json::as_str)
                .ok_or(CodecError::InvalidFieldValue)?;
            Ok(SearchField::Attribute {
                namespace: namespace.to_owned(),
                key: key.to_owned(),
            })
        }
        _ => Err(CodecError::InvalidFieldValue),
    }
}

fn item_json(item: &SearchItem) -> Json {
    let fields: Vec<Json> = item
        .fields
        .iter()
        .map(|field| {
            json!({
                "field": field_json(&field.field),
                "matched": field.matched,
                "excerpt": field.excerpt,
            })
        })
        .collect();
    json!({"id": hex(&item.id.0), "fields": fields})
}

/// Serialized byte length of one item, for response page budgeting.
pub fn item_size(item: &SearchItem) -> usize {
    serde_json::to_vec(&item_json(item))
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

/// Serializes the JSON response returned by `POST /app/v1/search`.
pub fn page_json(page: &SearchPage) -> Json {
    let items: Vec<Json> = page.items.iter().map(item_json).collect();
    json!({
        "items": items,
        "next": page.next.map(|cursor| hex(&cursor.0)),
        "source": match page.source {
            SearchSource::Node => "node",
        },
        "coverage": match page.coverage {
            SearchCoverage::All => "all",
        },
        "semantic": match page.semantic {
            SearchSemanticState::Unavailable => "unavailable",
            SearchSemanticState::Building => "building",
            SearchSemanticState::Ready => "ready",
        },
    })
}

pub fn decode_page(value: &Json) -> Result<SearchPage, CodecError> {
    let object = value.as_object().ok_or(CodecError::InvalidJson)?;
    if object.len() != 5 {
        return Err(CodecError::InvalidFieldValue);
    }
    let source = match object.get("source").and_then(Json::as_str) {
        Some("node") => SearchSource::Node,
        _ => return Err(CodecError::InvalidFieldValue),
    };
    let coverage = match object.get("coverage").and_then(Json::as_str) {
        Some("all") => SearchCoverage::All,
        _ => return Err(CodecError::InvalidFieldValue),
    };
    let semantic = match object.get("semantic").and_then(Json::as_str) {
        Some("unavailable") => SearchSemanticState::Unavailable,
        Some("building") => SearchSemanticState::Building,
        Some("ready") => SearchSemanticState::Ready,
        _ => return Err(CodecError::InvalidFieldValue),
    };
    let next = match object.get("next") {
        Some(Json::Null) => None,
        Some(Json::String(cursor)) => Some(SearchCursor(unhex(cursor)?)),
        _ => return Err(CodecError::InvalidFieldValue),
    };
    let items = object
        .get("items")
        .and_then(Json::as_array)
        .ok_or(CodecError::InvalidJson)?;
    if items.len() > MAX_SEARCH_PAGE_ITEMS as usize {
        return Err(CodecError::TooManyItems);
    }
    let items = items
        .iter()
        .map(|item| {
            let item = item.as_object().ok_or(CodecError::InvalidJson)?;
            if item.len() != 2 {
                return Err(CodecError::InvalidFieldValue);
            }
            let id = item
                .get("id")
                .and_then(Json::as_str)
                .ok_or(CodecError::InvalidJson)?;
            let id = unhex::<32>(id)?;
            let fields = item
                .get("fields")
                .and_then(Json::as_array)
                .ok_or(CodecError::InvalidJson)?;
            if fields.len() > MAX_SEARCH_FIELDS {
                return Err(CodecError::TooManyItems);
            }
            let fields = fields
                .iter()
                .map(|entry| {
                    let entry = entry.as_object().ok_or(CodecError::InvalidJson)?;
                    if entry.len() != 3 {
                        return Err(CodecError::InvalidFieldValue);
                    }
                    let field =
                        field_from_json(entry.get("field").ok_or(CodecError::InvalidJson)?)?;
                    let matched = entry
                        .get("matched")
                        .and_then(Json::as_bool)
                        .ok_or(CodecError::InvalidJson)?;
                    let excerpt = match entry.get("excerpt") {
                        Some(Json::Null) => None,
                        Some(Json::String(text)) => {
                            if text.chars().count() > MAX_SEARCH_EXCERPT_CHARS {
                                return Err(CodecError::InvalidFieldValue);
                            }
                            Some(text.clone())
                        }
                        _ => return Err(CodecError::InvalidFieldValue),
                    };
                    Ok(SearchItemField {
                        field,
                        matched,
                        excerpt,
                    })
                })
                .collect::<Result<Vec<_>, CodecError>>()?;
            Ok(SearchItem {
                id: ContentId(id),
                fields,
            })
        })
        .collect::<Result<Vec<_>, CodecError>>()?;
    Ok(SearchPage {
        items,
        next,
        source,
        coverage,
        semantic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::OrderOperator;
    use harmion_domain::{AttributeKey, AttributeValue};

    #[test]
    fn request_roundtrip_and_trailing_bytes() {
        let request = SearchRequest::Start {
            text: "同期 search".into(),
            fields: Some(vec![
                SearchField::Attribute {
                    namespace: "wiki".into(),
                    key: "title".into(),
                },
                SearchField::Body,
            ]),
            condition: Condition::And(vec![
                Condition::Kind("wiki".into()),
                Condition::Attribute {
                    key: AttributeKey {
                        namespace: "user".into(),
                        key: "status".into(),
                    },
                    predicate: crate::query::AttributePredicate::Eq(AttributeValue::String(
                        "9007199254740993".into(),
                    )),
                },
                Condition::LastEditedAt {
                    operator: OrderOperator::GreaterOrEqual,
                    utc_micros: i64::MIN,
                },
            ]),
            limit: 16,
        };
        let bytes = encode_request(&request).unwrap();
        assert_eq!(decode_request(&bytes).unwrap(), request);
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(decode_request(&trailing), Err(CodecError::TrailingBytes));

        let default = SearchRequest::Start {
            text: "x".into(),
            fields: None,
            condition: Condition::And(vec![]),
            limit: 1,
        };
        assert_eq!(
            decode_request(&encode_request(&default).unwrap()).unwrap(),
            default
        );

        let next = SearchRequest::Next {
            cursor: SearchCursor([7; 32]),
            limit: 32,
        };
        assert_eq!(
            decode_request(&encode_request(&next).unwrap()).unwrap(),
            next
        );
    }

    #[test]
    fn empty_explicit_fields_are_preserved_for_validation() {
        let request = SearchRequest::Start {
            text: "x".into(),
            fields: Some(Vec::new()),
            condition: Condition::And(vec![]),
            limit: 1,
        };
        assert_eq!(
            decode_request(&encode_request(&request).unwrap()).unwrap(),
            request
        );
        let duplicates = SearchRequest::Start {
            text: "x".into(),
            fields: Some(vec![SearchField::Body; MAX_SEARCH_FIELDS + 1]),
            condition: Condition::And(vec![]),
            limit: 1,
        };
        assert_eq!(
            decode_request(&encode_request(&duplicates).unwrap()).unwrap(),
            duplicates
        );
    }

    #[test]
    fn page_json_roundtrip() {
        let page = SearchPage {
            items: vec![SearchItem {
                id: ContentId([9; 32]),
                fields: vec![
                    SearchItemField {
                        field: SearchField::Attribute {
                            namespace: "wiki".into(),
                            key: "title".into(),
                        },
                        matched: true,
                        excerpt: Some("Alpha Page".into()),
                    },
                    SearchItemField {
                        field: SearchField::Body,
                        matched: false,
                        excerpt: None,
                    },
                ],
            }],
            next: Some(SearchCursor([3; 32])),
            source: SearchSource::Node,
            coverage: SearchCoverage::All,
            semantic: SearchSemanticState::Unavailable,
        };
        let json = page_json(&page);
        assert_eq!(decode_page(&json).unwrap(), page);
        let mut missing = json.clone();
        missing["items"][0]["fields"][0]
            .as_object_mut()
            .unwrap()
            .remove("excerpt");
        assert!(decode_page(&missing).is_err());
        assert_eq!(json["source"], "node");
        assert_eq!(json["coverage"], "all");
        assert_eq!(json["semantic"], "unavailable");
        assert_eq!(json["items"][0]["fields"][0]["field"]["type"], "attribute");
    }

    #[test]
    fn page_decoder_rejects_malformed_and_oversized_pages() {
        let page = SearchPage {
            items: vec![SearchItem {
                id: ContentId([1; 32]),
                fields: vec![SearchItemField {
                    field: SearchField::Body,
                    matched: true,
                    excerpt: Some("Alpha".into()),
                }],
            }],
            next: None,
            source: SearchSource::Node,
            coverage: SearchCoverage::All,
            semantic: SearchSemanticState::Unavailable,
        };
        let json = page_json(&page);
        let mut cases = Vec::new();
        for key in ["items", "next", "source", "coverage", "semantic"] {
            let mut copy = json.clone();
            copy.as_object_mut().unwrap().remove(key);
            cases.push(copy);
        }
        let mut copy = json.clone();
        copy["source"] = json!("other");
        cases.push(copy);
        let mut copy = json.clone();
        copy["coverage"] = json!("partial");
        cases.push(copy);
        let mut copy = json.clone();
        copy["semantic"] = json!("unknown");
        cases.push(copy);
        let mut copy = json.clone();
        copy["next"] = json!(false);
        cases.push(copy);
        let mut copy = json.clone();
        copy["items"][0]["id"] = json!("00");
        cases.push(copy);
        let mut copy = json.clone();
        copy["items"][0]["id"] = json!("gg");
        cases.push(copy);
        let mut copy = json.clone();
        copy["items"][0]["fields"][0]["field"] = json!({"type":"body","extra":1});
        cases.push(copy);
        let mut copy = json.clone();
        copy["items"][0]["fields"][0]["field"] =
            json!({"type":"attribute","namespace":"wiki","key":"title"});
        copy["items"][0]["fields"][0]["field"]
            .as_object_mut()
            .unwrap()
            .insert("extra".into(), json!(1));
        cases.push(copy);
        let mut copy = json.clone();
        copy["items"][0]["fields"][0]
            .as_object_mut()
            .unwrap()
            .remove("matched");
        cases.push(copy);
        let mut copy = json.clone();
        copy["items"][0]["fields"][0]["excerpt"] = json!("x".repeat(MAX_SEARCH_EXCERPT_CHARS + 1));
        cases.push(copy);
        let mut copy = json.clone();
        copy["items"][0]
            .as_object_mut()
            .unwrap()
            .insert("extra".into(), json!(true));
        cases.push(copy);
        let mut copy = json.clone();
        copy.as_object_mut()
            .unwrap()
            .insert("extra".into(), json!(true));
        cases.push(copy);
        let mut too_many_items = json.clone();
        too_many_items["items"] = Json::Array(
            (0..=MAX_SEARCH_PAGE_ITEMS)
                .map(|_| json["items"][0].clone())
                .collect(),
        );
        cases.push(too_many_items);
        let mut too_many_fields = json.clone();
        too_many_fields["items"][0]["fields"] = Json::Array(
            (0..=MAX_SEARCH_FIELDS)
                .map(|_| json["items"][0]["fields"][0].clone())
                .collect(),
        );
        cases.push(too_many_fields);
        for case in cases {
            assert!(decode_page(&case).is_err());
        }
    }
}
