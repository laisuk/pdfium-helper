/// Normalize text returned by the whole-page PDFium API.
#[doc(hidden)]
pub fn normalize_pdfium_page(text: &str) -> String {
    // CR and LF are both whitespace, so trimming before normalization is equivalent.
    let text = text.trim_end();
    let mut out = String::with_capacity(text.len() + 2);
    let mut newline_run = 0;
    let mut prev_cr = false;
    for ch in text.chars() {
        if ch == '\n' && prev_cr {
            prev_cr = false;
            continue;
        }
        prev_cr = ch == '\r';
        if ch == '\r' || ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push('\n');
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

    fn reference(text: &str) -> String {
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

    fn assert_matches_reference(input: &str) {
        assert_eq!(normalize_pdfium_page(input), reference(input), "{input:?}");
    }

    #[test]
    fn exhaustive_short_mixed_sequences() {
        fn visit(input: &mut String, remaining: usize) {
            assert_matches_reference(input);
            if remaining == 0 {
                return;
            }
            for ch in ['\r', '\n', ' ', '\t', '\u{3000}', '𠀀', '\0'] {
                input.push(ch);
                visit(input, remaining - 1);
                input.pop();
            }
        }
        visit(&mut String::new(), 6);
    }

    #[test]
    fn randomized_mixed_unicode_sequences() {
        let alphabet = [
            '\r', '\n', '\r', '\n', 'a', '文', '𠀀', '\0', '\u{fffd}', '\u{feff}', '\u{200b}',
            '\t', '\u{b}', '\u{c}', ' ', '\u{85}', '\u{a0}', '\u{1680}', '\u{2000}', '\u{200a}',
            '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}', '\u{3000}',
        ];
        let mut state = 0x1234_5678_u32;
        for len in (0..512).cycle().take(4096) {
            let mut input = String::new();
            for _ in 0..len {
                // Deterministic xorshift32, independent of platform and external RNGs.
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                input.push(alphabet[state as usize % alphabet.len()]);
            }
            assert_matches_reference(&input);
        }
    }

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
