//! Template-only frontmatter. Ordinary page bodies do not use frontmatter; a
//! template may carry `user.*` defaults that are copied to a new page.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateAttribute {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateContent {
    pub body: String,
    pub attributes: Vec<TemplateAttribute>,
}

fn split_frontmatter(body: &str) -> Option<(&str, &str)> {
    let after_open = body
        .strip_prefix("---\n")
        .or_else(|| body.strip_prefix("---\r\n"))?;
    let (close, close_len) = after_open
        .find("\n---\n")
        .map(|index| (index, "\n---\n".len()))
        .or_else(|| {
            after_open
                .find("\n---\r\n")
                .map(|index| (index, "\n---\r\n".len()))
        })?;
    let frontmatter = &after_open[..close];
    let rest_start = close + close_len;
    let rest = after_open.get(rest_start..).unwrap_or("");
    Some((frontmatter, rest))
}

/// Parse a template body. Only `user.<key>: value` lines become attributes; the
/// frontmatter is removed from the body returned to the editor.
pub fn parse_template(body: &str) -> TemplateContent {
    let Some((frontmatter, rest)) = split_frontmatter(body) else {
        return TemplateContent {
            body: body.to_owned(),
            attributes: Vec::new(),
        };
    };
    let mut attributes = Vec::new();
    for line in frontmatter.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let Some(key) = key.strip_prefix("user.") else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .or_else(|| {
                value
                    .strip_prefix('\'')
                    .and_then(|value| value.strip_suffix('\''))
            })
            .unwrap_or(value);
        attributes.push(TemplateAttribute {
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }
    TemplateContent {
        body: rest.to_owned(),
        attributes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_frontmatter_becomes_user_attributes() {
        let content = parse_template("---\nuser.status: active\nwiki.title: x\n---\nbody\n");
        assert_eq!(content.body, "body\n");
        assert_eq!(
            content.attributes,
            vec![TemplateAttribute {
                key: "status".to_owned(),
                value: "active".to_owned(),
            }]
        );
    }

    #[test]
    fn a_plain_body_is_unchanged() {
        let content = parse_template("body");
        assert_eq!(content.body, "body");
        assert!(content.attributes.is_empty());
    }

    #[test]
    fn crlf_frontmatter_keeps_the_body_start() {
        let content = parse_template("---\r\nuser.status: active\r\n---\r\nbody\r\n");
        assert_eq!(content.body, "body\r\n");
        assert_eq!(
            content.attributes,
            vec![TemplateAttribute {
                key: "status".to_owned(),
                value: "active".to_owned(),
            }]
        );
    }
}
