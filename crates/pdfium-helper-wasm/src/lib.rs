use wasm_bindgen::prelude::*;
#[wasm_bindgen]
pub fn reflow(text: &str, page_headers: bool, compact: bool) -> String {
    pdfium_helper::reflow_cjk_paragraphs(text, page_headers, compact)
}
#[wasm_bindgen]
pub fn normalize_page(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.trim().is_empty() { return "\n".into(); }
    let mut out = String::with_capacity(text.len()+2);
    let mut run = 0;
    for ch in text.trim_end().chars() {
        if ch == '\n' { run += 1; } else { run = 0; }
        if run <= 2 { out.push(ch); }
    }
    out.push_str("\n\n"); out
}
