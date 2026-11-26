/// Normalize text returned by the whole-page PDFium API.
#[doc(hidden)]
pub fn normalize_pdfium_page(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(text.len() + 2);
    let mut newline_run = 0;
    for ch in text.trim_end().chars() {
        if ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push(ch);
            }
        } else {
            newline_run = 0;
            out.push(ch);
        }
    }
    finish_page(&mut out);
    out
}

/// Format a page reconstructed from text objects, preserving internal line endings.
#[doc(hidden)]
pub fn normalize_reconstructed_page(text: &str) -> String {
    let mut out = text.trim_end().to_owned();
    finish_page(&mut out);
    out
}

fn finish_page(text: &mut String) {
    if !text.is_empty() {
        text.push('\n');
    }
    text.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_page_and_reconstructed_page_have_distinct_line_endings() {
        let input = "　　𠀀\r\n\r\n\r本文　\t";
        assert_eq!(normalize_pdfium_page(input), "　　𠀀\n\n本文\n\n");
        assert_eq!(
            normalize_reconstructed_page(input),
            "　　𠀀\r\n\r\n\r本文\n\n"
        );
        for blank in ["", "　\t\r\n"] {
            assert_eq!(normalize_pdfium_page(blank), "\n");
            assert_eq!(normalize_reconstructed_page(blank), "\n");
        }
    }
}
