use pdfium_helper::normalize_pdfium_page;

#[test]
fn compress_newlines_max_two() {
    assert_eq!(normalize_pdfium_page("a\n\n\n\nb"), "a\n\nb\n\n");
}

#[test]
fn empty_page_returns_single_newline() {
    assert_eq!(normalize_pdfium_page("　\r\n"), "\n");
}
