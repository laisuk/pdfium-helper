use std::collections::HashMap;
use unicode_general_category::{get_general_category, GeneralCategory};

fn bucket_y(y_mid: f32) -> i32 {
    const Y_BAND_STEP: f32 = 5.0;
    (y_mid / Y_BAND_STEP).floor() as i32
}

fn normalize_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_was_ws = false;

    for ch in s.chars() {
        if ch.is_whitespace() {
            if !last_was_ws {
                out.push(' ');
                last_was_ws = true;
            }
        } else {
            out.push(ch);
            last_was_ws = false;
        }
    }

    out.trim().to_string()
}

fn is_untrusted_overlay(norm: &str, repeat_count: usize) -> bool {
    repeat_count > 4
        && (3..=200).contains(&norm.chars().count())
        && !is_punctuation_or_symbol_only(norm)
}

/// Reconstruct a page from text objects in PDFium order.
#[doc(hidden)]
pub fn filter_overlay_objects(objects: impl IntoIterator<Item = (String, f32)>) -> String {
    const LINE_BUCKET_GAP: u32 = 3;
    let items: Vec<_> = objects
        .into_iter()
        .filter_map(|(raw, midpoint)| {
            let norm = normalize_whitespace(&raw);
            (!norm.is_empty()).then(|| (raw, norm, bucket_y(midpoint)))
        })
        .collect();
    let mut freq = HashMap::with_capacity(items.len());
    for (_, norm, bucket) in &items {
        *freq.entry((norm.as_str(), *bucket)).or_insert(0) += 1;
    }

    let mut out = String::new();
    let mut last_bucket: Option<i32> = None;
    for (raw, norm, bucket) in &items {
        if is_untrusted_overlay(norm, freq[&(norm.as_str(), *bucket)]) {
            continue;
        }
        if last_bucket.is_some_and(|last| bucket.abs_diff(last) >= LINE_BUCKET_GAP) {
            out.push('\n');
        }
        out.push_str(raw);
        last_bucket = Some(*bucket);
    }
    out
}

fn is_punctuation_or_symbol_only(s: &str) -> bool {
    let mut saw_char = false;

    for ch in s.chars() {
        if ch.is_whitespace() {
            continue;
        }

        saw_char = true;

        if !matches!(
            get_general_category(ch),
            GeneralCategory::ConnectorPunctuation
                | GeneralCategory::DashPunctuation
                | GeneralCategory::OpenPunctuation
                | GeneralCategory::ClosePunctuation
                | GeneralCategory::InitialPunctuation
                | GeneralCategory::FinalPunctuation
                | GeneralCategory::OtherPunctuation
                | GeneralCategory::MathSymbol
                | GeneralCategory::CurrencySymbol
                | GeneralCategory::ModifierSymbol
                | GeneralCategory::OtherSymbol
        ) {
            return false;
        }
    }

    saw_char
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_count_unicode_scalars() {
        let long = "𠀀".repeat(200);
        assert!(is_untrusted_overlay(&long, 5));
        assert!(!is_untrusted_overlay(&(long + "字"), 5));
        assert!(!is_untrusted_overlay("𠀀字", 5));
        assert!(is_untrusted_overlay("𠀀文字", 5));
        assert!(!is_untrusted_overlay("𠀀文字", 4));
    }

    #[test]
    fn buckets_and_reconstruction_preserve_object_order() {
        assert_eq!(bucket_y(-0.01), -1);
        assert_eq!(bucket_y(4.99), 0);
        assert_eq!(bucket_y(5.0), 1);
        let mut objects = vec![("first".into(), 15.0)];
        for raw in ["浮 水印", "浮　水印", " 浮 水印", "浮   水印", "浮 水印 "] {
            objects.push((raw.into(), 4.99));
        }
        objects.extend([("浮 水印".into(), 5.0), ("last".into(), -5.01)]);
        assert_eq!(filter_overlay_objects(objects), "first浮 水印\nlast");
    }

    #[test]
    fn repeated_punctuation_is_not_untrusted_overlay() {
        assert!(!is_untrusted_overlay("...", 4));
        assert!(!is_untrusted_overlay("......", 6));
        assert!(!is_untrusted_overlay("……", 10));
        assert!(!is_untrusted_overlay("！！！", 10));
        assert!(!is_untrusted_overlay("？？？", 10));
    }

    #[test]
    fn repeated_punctuation_and_symbols_are_not_untrusted_overlay() {
        // ASCII punctuation.
        assert!(!is_untrusted_overlay("...", 4));
        assert!(!is_untrusted_overlay("......", 6));
        assert!(!is_untrusted_overlay("------", 10));

        // CJK / Unicode punctuation.
        assert!(!is_untrusted_overlay("……", 10));
        assert!(!is_untrusted_overlay("！！！", 10));
        assert!(!is_untrusted_overlay("？？？", 10));
        assert!(!is_untrusted_overlay("。。。。。。", 10));

        // Box drawing.
        assert!(!is_untrusted_overlay("────────", 10));
        assert!(!is_untrusted_overlay("════════", 10));
        assert!(!is_untrusted_overlay("┼┼┼┼┼┼", 10));

        // Other symbols.
        assert!(!is_untrusted_overlay("★★★★★★", 10));
        assert!(!is_untrusted_overlay("■■■■■■", 10));
        assert!(!is_untrusted_overlay("→→→→→→", 10));

        // Actual repeated text must still be rejected.
        assert!(is_untrusted_overlay("萌主推剧", 6));
    }

    #[test]
    fn punctuation_or_symbol_only_requires_no_text() {
        assert!(is_punctuation_or_symbol_only("......"));
        assert!(is_punctuation_or_symbol_only("……！？"));
        assert!(is_punctuation_or_symbol_only("─┼─┼─"));
        assert!(is_punctuation_or_symbol_only("★ → ■"));

        assert!(!is_punctuation_or_symbol_only(""));
        assert!(!is_punctuation_or_symbol_only("   "));
        assert!(!is_punctuation_or_symbol_only("萌主推剧"));
        assert!(!is_punctuation_or_symbol_only("萌主......"));
    }
}
