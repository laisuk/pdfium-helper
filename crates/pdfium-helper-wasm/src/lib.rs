use std::io::Cursor;

use opencc_office_converter::{
    extract_docx_all_text_from_reader, extract_epub_all_text_from_reader,
    extract_odt_all_text_from_reader, EpubExtractOptions,
};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").into()
}

#[wasm_bindgen]
pub fn reflow(text: &str, page_headers: bool, compact: bool) -> String {
    pdfium_helper::reflow_cjk_paragraphs(text, page_headers, compact)
}

#[wasm_bindgen]
pub fn normalize_page(text: &str) -> String {
    pdfium_helper::normalize_pdfium_page(text)
}

#[wasm_bindgen]
pub fn reflow_with_heading_regex(
    text: &str,
    page_headers: bool,
    compact: bool,
    pattern: &str,
) -> Result<String, JsError> {
    pdfium_helper::reflow_with_heading_pattern(text, page_headers, compact, pattern)
        .map_err(|err| JsError::new(&format!("Invalid heading regex: {err}")))
}

/// Check whether the pattern is accepted by the reflow engine.
#[wasm_bindgen]
pub fn validate_heading_regex(pattern: &str) -> Result<(), JsError> {
    pdfium_helper::compile_heading_pattern(pattern)
        .map(|_| ())
        .map_err(|err| JsError::new(&format!("Invalid heading regex: {err}")))
}

#[wasm_bindgen]
pub fn filter_untrusted_overlay(
    text: &[u16],
    ends: &[u32],
    midpoints: &[f32],
) -> Result<String, JsError> {
    let objects = overlay_objects(text, ends, midpoints).map_err(JsError::new)?;
    Ok(pdfium_helper::normalize_reconstructed_page(
        &pdfium_helper::filter_overlay_objects(objects),
    ))
}

fn overlay_objects<'a>(
    text: &'a [u16],
    ends: &'a [u32],
    midpoints: &'a [f32],
) -> Result<impl Iterator<Item = (String, f32)> + 'a, &'static str> {
    if ends.len() != midpoints.len()
        || ends.last().copied().unwrap_or(0) as usize != text.len()
        || ends.windows(2).any(|pair| pair[0] > pair[1])
    {
        return Err("Invalid overlay batch: expected ordered UTF-16 end offsets and one midpoint per object");
    }
    let mut start = 0;
    Ok(ends.iter().zip(midpoints).map(move |(&end, &midpoint)| {
        let end = end as usize;
        let raw = String::from_utf16_lossy(&text[start..end]);
        start = end;
        (raw, midpoint)
    }))
}

/// Extract plain text from EPUB document bytes.
#[wasm_bindgen]
pub fn extract_epub(bytes: &[u8]) -> Result<String, JsError> {
    extract_epub_all_text_from_reader(Cursor::new(bytes), EpubExtractOptions::default())
        .map_err(|err| JsError::new(&format!("EPUB extraction failed: {err}")))
}

/// Extract plain text from DOCX document bytes.
#[wasm_bindgen]
pub fn extract_docx(bytes: &[u8]) -> Result<String, JsError> {
    extract_docx_all_text_from_reader(Cursor::new(bytes), false, true)
        .map_err(|err| JsError::new(&format!("DOCX extraction failed: {err}")))
}

/// Extract plain text from ODT document bytes.
#[wasm_bindgen]
pub fn extract_odt(bytes: &[u8]) -> Result<String, JsError> {
    extract_odt_all_text_from_reader(Cursor::new(bytes))
        .map_err(|err| JsError::new(&format!("ODT extraction failed: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_normalization_matches_native_contract() {
        assert_eq!(
            normalize_page("　　𠀀\r\n\n\r本文　 "),
            "　　𠀀\n\n本文\n\n"
        );
        assert_eq!(normalize_page("　\r\n"), "\n");
    }

    #[test]
    fn overlay_batch_preserves_internal_line_endings_and_surrogates() {
        let text: Vec<_> = "前𠀀\r\n\n\n後".encode_utf16().collect();
        let ends = [3, text.len() as u32];
        assert_eq!(
            filter_untrusted_overlay(&text, &ends, &[5.0, 5.0]).unwrap(),
            "前𠀀\r\n\n\n後\n\n"
        );
        assert_eq!(filter_untrusted_overlay(&[], &[], &[]).unwrap(), "\n");
        assert!(overlay_objects(&text, &[10, text.len() as u32], &[0.0; 2]).is_err());
    }
}
