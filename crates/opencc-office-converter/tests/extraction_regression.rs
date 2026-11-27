#![cfg(feature = "extractor")]

use opencc_office_converter::{
    extract_docx_all_text, extract_docx_all_text_from_reader, extract_epub_all_text,
    extract_epub_all_text_from_reader, extract_odt_all_text, extract_odt_all_text_from_reader,
    EpubExtractOptions,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Cursor;
use std::path::Path;

fn extract_both(archive: &str, options: bool) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/extraction/fixtures")
        .join(archive);
    let bytes = fs::read(&path).unwrap();
    let source = Cursor::new(bytes.as_slice());
    let (path_text, reader_text) = match path.extension().and_then(|ext| ext.to_str()) {
        Some("epub") => {
            let options = EpubExtractOptions {
                include_part_headings: options,
                normalize_newlines: !options,
                skip_nav_documents: !options,
            };
            (
                extract_epub_all_text(&path, options).unwrap(),
                extract_epub_all_text_from_reader(source, options).unwrap(),
            )
        }
        Some("docx") => (
            extract_docx_all_text(&path, options, !options).unwrap(),
            extract_docx_all_text_from_reader(source, options, !options).unwrap(),
        ),
        Some("odt") => (
            extract_odt_all_text(&path).unwrap(),
            extract_odt_all_text_from_reader(source).unwrap(),
        ),
        _ => panic!("unknown archive format"),
    };
    assert!(
        path_text == reader_text,
        "path and cursor differ for {archive}"
    );
    reader_text
}

#[test]
fn matches_baseline_bytes() {
    for (archive, options, golden) in [
        (
            "sample.epub",
            false,
            &include_bytes!("extraction/expected/epub.txt")[..],
        ),
        (
            "sample.epub",
            true,
            &include_bytes!("extraction/expected/epub-options.txt")[..],
        ),
        (
            "sample.docx",
            false,
            &include_bytes!("extraction/expected/docx.txt")[..],
        ),
        (
            "sample.docx",
            true,
            &include_bytes!("extraction/expected/docx-options.txt")[..],
        ),
        (
            "sample.odt",
            false,
            &include_bytes!("extraction/expected/odt.txt")[..],
        ),
    ] {
        assert_eq!(
            extract_both(archive, options).as_bytes(),
            golden,
            "{archive}, options={options}"
        );
    }
}

#[test]
fn matches_large_baseline_hashes() {
    for (archive, baseline) in [
        (
            "large.epub",
            "94c71334e80e00f424542b3cc1d9c0c43216cdaf8ecc4ffc364f6437fdcc9568",
        ),
        (
            "large.docx",
            "29361f15c9c29cc2459e1734be2e3448a1bf77b7d566ec23c5d07866a75f7cc7",
        ),
        (
            "large.odt",
            "d408889f9431f42f5d5800c09ad6c18364f6f590bfdd7dca34a314a97e86bea0",
        ),
    ] {
        let text = extract_both(archive, false);
        assert_eq!(
            format!("{:x}", Sha256::digest(text.as_bytes())),
            baseline,
            "{archive}"
        );
    }
}
