//! Pdfium native loading, PDF text extraction, and CJK-aware paragraph reflow.
//!
//! Start with [`PdfiumLibrary::load_with_fallbacks()`] to load Pdfium, then use
//! [`extract_pdf_text_pdfium()`] or [`extract_pdf_pages_with_callback_pdfium()`]
//! to extract text and [`reflow_cjk_paragraphs()`] to reflow it.
//!
//! # Features
//!
//! Default features are empty. Enable `pdfium-embed` to embed a precompressed,
//! platform-specific Pdfium library and extract it to a versioned cache file
//! when needed. Decompression uses a vendored pure Rust decoder adapted from
//! ruzstd 0.9.0 with selected v0.9.1 and subsequent upstream decoder fixes.
//! Decoding requires no native Zstandard library or C compiler. Pdfium itself
//! remains a dynamically loaded native library.
//!
//! The decoder is internal and compiled only with `pdfium-embed`. It decodes
//! one Zstandard frame, supports frames with or without a declared content size,
//! and supports history windows up to 128 MiB with lazy allocation. The decoder
//! consumes frame checksums without validating them. Zstandard decoding
//! dictionaries are unsupported.
//!
//! This crate is intended for internal Git-based use (`publish = false`).
//! Generate API documentation locally with
//! `cargo doc -p pdfium-helper --no-deps --features pdfium-embed`.

mod cjk_text;
mod overlay_filter;
mod page_normalization;
#[cfg(not(target_arch = "wasm32"))]
mod pdfium_loader;
#[cfg(not(target_arch = "wasm32"))]
mod pdfium_text;
mod punct_sets;
mod reflow_helper;
mod utils;

#[allow(clippy::upper_case_acronyms)]
#[cfg(all(feature = "pdfium-embed", not(target_arch = "wasm32")))]
mod zstd;

pub use overlay_filter::filter_overlay_objects;
pub use page_normalization::{normalize_pdfium_page, normalize_reconstructed_page};
#[cfg(not(target_arch = "wasm32"))]
pub use pdfium_loader::{detect_platform_folder, PdfiumLibrary, PdfiumLoadError};
#[cfg(not(target_arch = "wasm32"))]
pub use pdfium_text::{
    extract_pdf_pages_with_callback_pdfium, extract_pdf_text_pdfium, PdfiumExtractError,
};
#[doc(hidden)]
pub use reflow_helper::compile_heading_pattern;
pub use reflow_helper::reflow_cjk_paragraphs;
pub use reflow_helper::reflow_cjk_paragraphs_with_heading_regex;
pub use reflow_helper::reflow_with_heading_pattern;
pub use utils::*;

// #[cfg(test)]
// mod tests {
//     use super::*;
//
//     #[test]
//     fn it_works() {
//         let result = add(2, 2);
//         assert_eq!(result, 4);
//     }
// }
