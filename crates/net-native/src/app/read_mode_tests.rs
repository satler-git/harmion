use super::read_mode;

fn headers(value: Option<&'static str>) -> hyper::HeaderMap {
    let mut headers = hyper::HeaderMap::new();
    if let Some(value) = value {
        headers.insert(harmion_protocol::EDIT_TOKENS_HEADER, value.parse().unwrap());
    }
    headers
}

fn format(value: Option<&'static str>) -> hyper::HeaderMap {
    let mut headers = hyper::HeaderMap::new();
    if let Some(value) = value {
        headers.insert(
            harmion_protocol::EDIT_TOKEN_FORMAT_HEADER,
            value.parse().unwrap(),
        );
    }
    headers
}

fn mode(edit_tokens: bool, format: harmion_protocol::TokenFormat) -> super::ReadMode {
    super::ReadMode {
        edit_tokens,
        format,
    }
}

#[test]
fn absent_or_explicit_edit_keeps_tokens() {
    assert_eq!(
        read_mode(&headers(None)),
        Ok(mode(true, harmion_protocol::TokenFormat::V1))
    );
    assert_eq!(
        read_mode(&headers(Some("edit"))),
        Ok(mode(true, harmion_protocol::TokenFormat::V1))
    );
}

#[test]
fn none_disables_tokens_and_invalid_values_are_rejected() {
    assert_eq!(
        read_mode(&headers(Some("none"))),
        Ok(mode(false, harmion_protocol::TokenFormat::V1))
    );
    assert_eq!(
        read_mode(&format(Some("2"))),
        Ok(mode(true, harmion_protocol::TokenFormat::V2))
    );
    assert_eq!(
        read_mode(&format(Some("1"))),
        Ok(mode(true, harmion_protocol::TokenFormat::V1))
    );
    assert!(read_mode(&format(Some("3"))).is_err());
    assert!(read_mode(&headers(Some("maybe"))).is_err());

    let mut duplicate = headers(Some("none"));
    duplicate.append(
        harmion_protocol::EDIT_TOKENS_HEADER,
        "edit".parse().unwrap(),
    );
    assert!(read_mode(&duplicate).is_err());
}
