#[test]
fn renders_text_only_diagram_labels() {
    // CI runners may have no system fonts; the renderer then draws no text.
    let fonts = super::svg_fonts();
    let has_font = fonts
        .query(&resvg::usvg::fontdb::Query {
            families: &[resvg::usvg::fontdb::Family::SansSerif],
            ..Default::default()
        })
        .is_some();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40"><text x="2" y="28" font-family="sans-serif" font-size="24">Folio</text></svg>"#;
    let png = super::svg_preview(svg.as_bytes().to_vec()).unwrap();
    let image = tiny_skia::Pixmap::decode_png(&png).unwrap();
    assert_eq!((image.width(), image.height()), (120, 40));
    if has_font {
        assert!(image.pixels().iter().any(|p| p.alpha() > 0));
    }
}
