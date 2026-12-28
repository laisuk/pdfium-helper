//! Office and EPUB package conversion with pluggable text conversion.
//!
//! This module provides [`OfficeConverter`], a ZIP-to-ZIP conversion engine for
//! Office Open XML, OpenDocument, and EPUB containers. The package layer is kept
//! independent of a particular OpenCC implementation through [`TextConverter`].
//!
//! # Supported formats
//!
//! - DOCX (`word/document.xml`)
//! - XLSX (`xl/sharedStrings.xml` and worksheet inline strings)
//! - PPTX (slides, notes, slide masters, slide layouts, and comments)
//! - ODT / ODS / ODP (`content.xml`)
//! - EPUB (`.xhtml`, `.html`, `.opf`, and `.ncx`)
//!
//! # I/O model
//!
//! Two public frontends share the same generic ZIP streaming core:
//!
//! - [`OfficeConverter::convert_path_stream`] is the desktop-oriented path API.
//!   It streams from an input file into a temporary output file and publishes
//!   the completed archive after validation. Replacement is atomic on Unix;
//!   Windows uses native replacement without an atomicity guarantee.
//! - [`OfficeConverter::convert_bytes`] is the fully in-memory API. It accepts
//!   package bytes and returns a rebuilt `Vec<u8>` without filesystem I/O.
//!
//! Only selected XML/XHTML entries are materialized as UTF-8 strings. Other ZIP
//! entries are raw-copied where possible, avoiding full decompression of the package.
//! EPUB output preserves the required packaging rule that `mimetype` is emitted
//! first and stored without compression.
//!
//! # Example
//!
//! ```no_run
//! use opencc_office_converter::OfficeConverter;
//! # fn main() -> std::io::Result<()> {
//! let converter = |input: &str| input.to_owned();
//!
//! OfficeConverter::convert_path_stream(
//!     "input.docx",
//!     "output.docx",
//!     "docx",
//!     &converter,
//!     true,
//! )?;
//! # Ok(())
//! # }
//! ```
mod zip;

#[cfg(feature = "extractor")]
mod epub_helper;
#[cfg(feature = "extractor")]
mod extraction_xml;
#[cfg(feature = "extractor")]
mod open_doc_helper;
#[cfg(feature = "extractor")]
mod open_xml_helper;

#[cfg(feature = "extractor")]
pub use epub_helper::{
    extract_epub_all_text, extract_epub_all_text_from_reader, EpubError,
    ExtractOptions as EpubExtractOptions,
};
#[cfg(feature = "extractor")]
pub use open_doc_helper::{extract_odt_all_text, extract_odt_all_text_from_reader, OdtError};
#[cfg(feature = "extractor")]
pub use open_xml_helper::{extract_docx_all_text, extract_docx_all_text_from_reader, OpenXmlError};

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};

use crate::zip::{
    write::{ExtendedFileOptions, FileOptions},
    CompressionMethod, ZipArchive, ZipWriter,
};
use regex::{Captures, Regex};

/// Abstraction used by [`OfficeConverter`] to transform textual document parts.
///
/// Implement this trait for any configured text conversion backend. A blanket
/// implementation is provided for closures and function values with the same
/// signature, which is convenient for adapters and tests.
pub trait TextConverter {
    /// Converts one UTF-8 text fragment.
    fn convert(&self, input: &str) -> String;
}

impl<F> TextConverter for F
where
    F: Fn(&str) -> String,
{
    fn convert(&self, input: &str) -> String {
        self(input)
    }
}

/// Result returned by the path-based document conversion API.
pub struct ConversionResult {
    /// Whether the conversion completed successfully.
    ///
    /// Successful calls currently always return `true`; conversion failures are
    /// represented by the surrounding [`io::Result`].
    pub success: bool,
    /// Human-readable completion message.
    pub message: Box<str>,
}

/// Converts text-bearing parts inside ZIP-based Office and EPUB documents.
///
/// The type is stateless. Both byte and file frontends delegate to the same
/// generic ZIP conversion core so conversion semantics remain consistent.
pub struct OfficeConverter;

struct FontPatterns {
    docx: Regex,
    xlsx: Regex,
    pptx: Regex,
    odt: Regex,
    epub: Regex,
}

impl FontPatterns {
    fn new() -> Self {
        Self {
            docx: Regex::new(r#"(w:(?:eastAsia|ascii|hAnsi|cs)=")(.*?)(")"#).unwrap(),
            xlsx: Regex::new(r#"(val=")(.*?)(")"#).unwrap(),
            pptx: Regex::new(r#"(typeface=")(.*?)(")"#).unwrap(),
            odt: Regex::new(
                r#"((?:style:font-name(?:-asian|-complex)?|svg:font-family|style:name)=['"])([^'"]+)(['"])"#,
            )
                .unwrap(),
            epub: Regex::new(r#"(font-family\s*:\s*)([^;"']+)"#).unwrap(),
        }
    }

    fn get_pattern(&self, format: &str) -> Option<&Regex> {
        match format {
            "docx" => Some(&self.docx),
            "xlsx" => Some(&self.xlsx),
            "pptx" => Some(&self.pptx),
            "odt" | "ods" | "odp" => Some(&self.odt),
            "epub" => Some(&self.epub),
            _ => None,
        }
    }
}

struct XlsxPatterns {
    any_cell: Regex,
    text_node: Regex,
}

impl XlsxPatterns {
    fn new() -> Self {
        Self {
            any_cell: Regex::new(r#"<c\b[^>]*>.*?</c>"#).unwrap(),
            text_node: Regex::new(r#"(<t\b[^>]*>)(.*?)(</t>)"#).unwrap(),
        }
    }
}

thread_local! {
    static FONT_PATTERNS: FontPatterns = FontPatterns::new();
    static XLSX_PATTERNS: XlsxPatterns = XlsxPatterns::new();
}

impl OfficeConverter {
    /// Converts a document from `input_path` to `output_path`.
    ///
    /// This compatibility convenience method delegates directly to
    /// [`Self::convert_path_stream`]. The output is written through a sibling
    /// temporary file and published only after ZIP validation succeeds.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid formats, unreadable input, identical input and
    /// output paths, malformed ZIP packages, missing required EPUB metadata, or
    /// write/validation failures.
    pub fn convert<C>(
        input_path: &str,
        output_path: &str,
        format: &str,
        converter: &C,
        keep_font: bool,
    ) -> io::Result<ConversionResult>
    where
        C: TextConverter + ?Sized,
    {
        Self::convert_path_stream(input_path, output_path, format, converter, keep_font)
    }

    /// Converts an Office or EPUB package entirely in memory.
    ///
    /// The input archive is read from `input_zip`; only target XML/XHTML entries
    /// are decoded and converted, while non-target entries are raw-copied when
    /// possible. The returned tuple contains the rebuilt ZIP bytes and the number
    /// of converted package entries. No filesystem I/O is performed.
    ///
    /// # Errors
    ///
    /// Returns an error when the input is empty or not a readable ZIP, the format
    /// is unsupported, a required EPUB `mimetype` entry is missing, no convertible
    /// parts are found, or package reconstruction fails.
    pub fn convert_bytes<C>(
        input_zip: &[u8],
        format: &str,
        converter: &C,
        keep_font: bool,
    ) -> io::Result<(Vec<u8>, usize)>
    where
        C: TextConverter + ?Sized,
    {
        Self::validate_input_zip(input_zip)?;
        let format = Self::normalize_format(format)?;
        let reader = Cursor::new(input_zip);

        let out_cursor = Cursor::new(Vec::<u8>::new());
        let mut z_out = ZipWriter::new(out_cursor);

        let result =
            Self::convert_zip_stream(reader, &mut z_out, &format, converter, keep_font);
        let (out_cursor, converted_count) = z_out.finish_after(result)?;
        let out_bytes = out_cursor.into_inner();
        Self::validate_zip_bytes(&out_bytes)?;
        Ok((out_bytes, converted_count))
    }

    /// Converts a document using streaming native file I/O.
    ///
    /// Unlike [`Self::convert_bytes`], this desktop-oriented API does not retain
    /// complete input and output archives in memory. It streams the input ZIP from
    /// disk and writes a validated temporary ZIP before safely replacing the
    /// requested output path. Both APIs share the same conversion engine.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid formats, unreadable files, identical input and
    /// output paths, malformed archives, conversion failures, or output publication
    /// failures.
    pub fn convert_path_stream<C>(
        input_path: &str,
        output_path: &str,
        format: &str,
        converter: &C,
        keep_font: bool,
    ) -> io::Result<ConversionResult>
    where
        C: TextConverter + ?Sized,
    {
        let format = Self::normalize_format(format)?;
        let in_path_abs = Path::new(input_path)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(input_path));
        let out_path = Path::new(output_path);

        let out_path_abs = out_path
            .canonicalize()
            .unwrap_or_else(|_| out_path.to_path_buf());

        if out_path_abs == in_path_abs {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "output_path must differ from input_path",
            ));
        }

        replace_with_temp(out_path, |zip_writer| {
            let file = File::open(input_path)?;
            let reader = BufReader::new(file);

            Self::convert_zip_stream(reader, zip_writer, &format, converter, keep_font)?;

            Ok(())
        })?;

        Ok(ConversionResult {
            success: true,
            message: "Conversion completed.".into(),
        })
    }

    fn convert_zip_stream<R, W, C>(
        reader: R,
        z_out: &mut ZipWriter<W>,
        format: &str,
        converter: &C,
        keep_font: bool,
    ) -> io::Result<usize>
    where
        R: Read + Seek,
        W: Write + Seek,
        C: TextConverter + ?Sized,
    {
        let mut zin = ZipArchive::new(reader)?;
        let mut converted_count = 0;

        let mut mimetype_index: Option<usize> = None;
        if format.eq_ignore_ascii_case("epub") {
            mimetype_index = Self::find_mimetype_index(&mut zin)?;
            if mimetype_index.is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "EPUB is missing required mimetype entry",
                ));
            }

            if let Some(mi) = mimetype_index {
                let mut entry = zin.by_index(mi)?;
                let name = entry.name().replace('\\', "/");

                if !Self::is_unsafe_zip_name(&name) && !entry.is_dir() && name == "mimetype" {
                    let mut buf = Vec::new();
                    entry.read_to_end(&mut buf)?;

                    let opts: FileOptions<'_, ExtendedFileOptions> =
                        FileOptions::default().compression_method(CompressionMethod::Stored);

                    z_out.start_file("mimetype", opts)?;
                    z_out.write_all(&buf)?;
                }
            }
        }

        for i in 0..zin.len() {
            if format.eq_ignore_ascii_case("epub") && mimetype_index == Some(i) {
                continue;
            }

            let mut entry = zin.by_index(i)?;
            let name = entry.name().replace('\\', "/");

            if Self::is_unsafe_zip_name(&name) {
                continue;
            }

            if entry.is_dir() || name.ends_with('/') {
                let opts: FileOptions<'_, ExtendedFileOptions> =
                    FileOptions::default().compression_method(CompressionMethod::Stored);
                z_out.add_directory(name, opts)?;
                continue;
            }

            if Self::is_target_entry(format, &name) {
                let mut content = String::new();
                entry.read_to_string(&mut content)?;

                let converted =
                    Self::convert_text_entry(content, format, &name, converter, keep_font);

                let opts: FileOptions<'_, ExtendedFileOptions> =
                    FileOptions::default().compression_method(CompressionMethod::Deflated);

                z_out.start_file(name, opts)?;
                z_out.write_all(converted.as_bytes())?;
                converted_count += 1;
            } else {
                z_out.raw_copy_file(entry)?;
            }
        }

        if converted_count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("No valid XML/XHTML fragments were converted for format '{format}'."),
            ));
        }

        Ok(converted_count)
    }

    /// Converts one selected XML/XHTML package entry.
    ///
    /// Font declarations are temporarily protected when requested. XLSX worksheet
    /// parts use narrow inline-string conversion so formulas and non-text cell
    /// metadata are not modified.
    fn convert_text_entry<C>(
        mut content: String,
        format: &str,
        name: &str,
        converter: &C,
        keep_font: bool,
    ) -> String
    where
        C: TextConverter + ?Sized,
    {
        let mut font_map = HashMap::new();
        let is_xlsx = format.eq_ignore_ascii_case("xlsx");
        let should_mask_fonts = keep_font && (!is_xlsx || Self::is_xlsx_shared_strings(name));

        if should_mask_fonts {
            Self::mask_font(&mut content, format, &mut font_map);
        }

        let converted = if is_xlsx {
            Self::convert_xlsx_entry(&content, name, converter)
        } else {
            converter.convert(&content)
        };

        Self::restore_fonts(converted, &font_map)
    }

    /// Restore markers in the converted text without rescanning inserted fonts.
    fn restore_fonts(converted: String, font_map: &HashMap<String, String>) -> String {
        if font_map.is_empty() {
            return converted;
        }

        const PREFIX: &str = "__F_O_N_T_";
        let mut restored = String::with_capacity(converted.len());
        let mut cursor = 0;
        while let Some(offset) = converted[cursor..].find(PREFIX) {
            let start = cursor + offset;
            restored.push_str(&converted[cursor..start]);
            let prefix_end = start + PREFIX.len();
            let replacement = converted[prefix_end..].find('_').and_then(|offset| {
                let end = prefix_end + offset + 1;
                font_map.get(&converted[start..end]).map(|font| (end, font))
            });
            if let Some((end, font)) = replacement {
                restored.push_str(font);
                cursor = end;
            } else {
                // Preserve unknown/incomplete markers and still find later known ones.
                restored.push_str(PREFIX);
                cursor = prefix_end;
            }
        }
        restored.push_str(&converted[cursor..]);
        restored
    }

    fn validate_input_zip(input_zip: &[u8]) -> io::Result<()> {
        if input_zip.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "input ZIP bytes must not be empty",
            ));
        }
        Ok(())
    }

    fn normalize_format(format: &str) -> io::Result<String> {
        let normalized = format.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "format must not be empty",
            ));
        }

        if !Self::is_supported_format(&normalized) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Unsupported Office/EPUB format: '{format}'."),
            ));
        }

        Ok(normalized)
    }

    fn is_supported_format(format: &str) -> bool {
        matches!(
            format,
            "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "epub"
        )
    }

    fn validate_zip_bytes(bytes: &[u8]) -> io::Result<()> {
        let cursor = Cursor::new(bytes);
        let _ = ZipArchive::new(cursor)?;
        Ok(())
    }

    fn validate_zip_file(path: &Path) -> io::Result<()> {
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let _ = ZipArchive::new(reader)?;
        Ok(())
    }

    /// Determines whether a ZIP entry contains text that should be converted.
    ///
    /// Entry matching is case-insensitive and path separators are normalized. PPTX
    /// conversion includes slide text, notes, slide masters, slide layouts, and
    /// comments; relationship parts and unrelated package XML remain untouched.
    fn is_target_entry(format: &str, name: &str) -> bool {
        let normalized = name.replace('\\', "/");
        let lower = normalized.to_ascii_lowercase();

        match format {
            "docx" => lower == "word/document.xml",
            "xlsx" => {
                lower == "xl/sharedstrings.xml"
                    || (lower.starts_with("xl/worksheets/") && lower.ends_with(".xml"))
            }
            "pptx" => {
                if !lower.starts_with("ppt/") || !lower.ends_with(".xml") {
                    return false;
                }

                lower.starts_with("ppt/slides/")
                    || lower.starts_with("ppt/notesslides/")
                    || lower.starts_with("ppt/slidemasters/")
                    || lower.starts_with("ppt/slidelayouts/")
                    || lower.starts_with("ppt/comments/")
                    || lower == "ppt/commentauthors.xml"
            }
            "odt" | "ods" | "odp" => lower == "content.xml",
            "epub" => {
                lower.ends_with(".xhtml")
                    || lower.ends_with(".opf")
                    || lower.ends_with(".ncx")
                    || lower.ends_with(".html")
            }
            _ => false,
        }
    }

    #[inline]
    fn is_xlsx_shared_strings(name: &str) -> bool {
        name.eq_ignore_ascii_case("xl/sharedStrings.xml")
    }

    #[inline]
    fn is_xlsx_worksheet(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        lower.starts_with("xl/worksheets/") && lower.ends_with(".xml")
    }

    /// Converts one XLSX XML part using narrow spreadsheet-safe rules.
    ///
    /// Shared strings are converted as a whole document. Worksheet XML converts
    /// only `<t>` nodes inside `inlineStr` cells, leaving formulas untouched.
    fn convert_xlsx_entry<C>(content: &str, name: &str, converter: &C) -> String
    where
        C: TextConverter + ?Sized,
    {
        if Self::is_xlsx_shared_strings(name) {
            return converter.convert(content);
        }

        if Self::is_xlsx_worksheet(name) {
            return XLSX_PATTERNS.with(|patterns| {
                patterns
                    .any_cell
                    .replace_all(content, |cell_caps: &Captures| {
                        let cell_xml = cell_caps.get(0).map(|m| m.as_str()).unwrap_or_default();

                        if !Self::is_inline_string_cell(cell_xml) {
                            return cell_xml.to_owned();
                        }

                        patterns
                            .text_node
                            .replace_all(cell_xml, |text_caps: &Captures| {
                                let open_tag =
                                    text_caps.get(1).map(|m| m.as_str()).unwrap_or_default();
                                let inner_text =
                                    text_caps.get(2).map(|m| m.as_str()).unwrap_or_default();
                                let close_tag =
                                    text_caps.get(3).map(|m| m.as_str()).unwrap_or_default();

                                if inner_text.is_empty() {
                                    return text_caps
                                        .get(0)
                                        .map(|m| m.as_str().to_owned())
                                        .unwrap_or_default();
                                }

                                let converted = converter.convert(inner_text);
                                let mut out = String::with_capacity(
                                    open_tag.len() + converted.len() + close_tag.len(),
                                );
                                out.push_str(open_tag);
                                out.push_str(&converted);
                                out.push_str(close_tag);
                                out
                            })
                            .into_owned()
                    })
                    .into_owned()
            });
        }

        content.to_owned()
    }

    fn find_mimetype_index<R: Read + Seek>(zin: &mut ZipArchive<R>) -> io::Result<Option<usize>> {
        for i in 0..zin.len() {
            let entry = zin.by_index(i)?;
            let name = entry.name().replace('\\', "/");
            if name == "mimetype" {
                return Ok(Some(i));
            }
        }
        Ok(None)
    }

    /// Returns whether a ZIP entry name could escape the archive root.
    ///
    /// ZIP entry names are archive paths rather than native filesystem paths, so
    /// validate both slash styles explicitly. This rejects Unix-style absolute
    /// paths, Windows drive-relative paths, alternate data streams, NULs, and any `..` component.
    #[inline]
    fn is_unsafe_zip_name(name: &str) -> bool {
        crate::zip::unsafe_path(name)
    }

    fn mask_font(xml: &mut String, format: &str, font_map: &mut HashMap<String, String>) {
        FONT_PATTERNS.with(|patterns| {
            if let Some(re) = patterns.get_pattern(format) {
                let mut result_str = String::with_capacity(xml.len() + xml.len() / 10);
                let mut last_end = 0;

                for (counter, caps) in re.captures_iter(xml).enumerate() {
                    let marker = format!("__F_O_N_T_{}_", counter);
                    font_map.insert(marker.clone(), caps[2].to_string());

                    let mat = caps.get(0).unwrap();
                    result_str.push_str(&xml[last_end..mat.start()]);
                    result_str.push_str(&caps[1]);
                    result_str.push_str(&marker);

                    if caps.len() > 3 {
                        result_str.push_str(&caps[3]);
                    }

                    last_end = mat.end();
                }

                result_str.push_str(&xml[last_end..]);
                *xml = result_str;
            }
        });
    }

    #[inline]
    fn is_inline_string_cell(cell_xml: &str) -> bool {
        let Some(tag_end) = cell_xml.find('>') else {
            return false;
        };

        let open_tag = &cell_xml[..tag_end];
        open_tag.contains(r#"t="inlineStr""#) || open_tag.contains("t='inlineStr'")
    }
}

/// Owns only a file successfully created with `create_new`. Failed creation never
/// installs a guard, so a collision cannot cause another operation's file removal.
struct TempOutput {
    path: PathBuf,
    committed: bool,
}

impl TempOutput {
    fn create(final_out: &Path) -> io::Result<(Self, File)> {
        use std::collections::hash_map::RandomState;
        use std::hash::BuildHasher;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = final_out
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        // RandomState supplies independently seeded names; the counter also separates
        // calls within a process. Exclusive creation, not randomness, ensures ownership.
        let random = RandomState::new();
        for _ in 0..128 {
            let nonce = random.hash_one((std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let path = parent.join(format!(".opencc-{nonce:016x}.tmp"));
            match fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    return Ok((
                        Self {
                            path,
                            committed: false,
                        },
                        file,
                    ))
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique output temporary file",
        ))
    }

    fn replace(&mut self, final_out: &Path) -> io::Result<()> {
        OfficeConverter::validate_zip_file(&self.path)?;
        // Unix: same-filesystem rename atomically replaces the directory entry,
        // including read-only files when directory permissions allow it.
        // Windows: std uses native replacement (MoveFileExW on Rust 1.75).
        // Read-only destinations and sharing/ACL failures propagate unchanged;
        // attributes are never cleared. No delete/copy fallback is attempted here.
        // Windows/filesystem-specific atomicity is not guaranteed. Neither this
        // renames nor ZIP validation provides power-loss durability (no fsync).
        fs::rename(&self.path, final_out)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for TempOutput {
    fn drop(&mut self) {
        if !self.committed {
            // Best effort: cleanup itself can fail if directory permissions change.
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Finish and close the ZIP before validation and replacement. Declaring the
/// guard before the writer ensures the file handle closes before cleanup on errors
/// or unwinding, including on Windows.
fn replace_with_temp(
    final_out: &Path,
    write_zip: impl FnOnce(&mut ZipWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    let (mut guard, zip_file) = TempOutput::create(final_out)?;
    {
        let mut zw = ZipWriter::new(zip_file);
        let result = write_zip(&mut zw);
        drop(zw.finish_after(result)?);
    }
    guard.replace(final_out)
}

#[cfg(test)]
mod tests {
    include!("security_tests.rs");
    use super::*;

    #[test]
    fn font_restoration_known_markers() {
        let fonts = HashMap::from([
            ("__F_O_N_T_0_".to_owned(), "宋体".to_owned()),
            ("__F_O_N_T_10_".to_owned(), "Arial".to_owned()),
        ]);
        assert_eq!(
            OfficeConverter::restore_fonts(
                "前__F_O_N_T_10___F_O_N_T_0_ / __F_O_N_T_0_后".to_owned(),
                &fonts,
            ),
            "前Arial宋体 / 宋体后"
        );
    }

    #[test]
    fn font_restoration_preserves_unknown_and_incomplete_markers() {
        let fonts = HashMap::from([("__F_O_N_T_0_".to_owned(), "宋体".to_owned())]);
        let input = "__F_O_N_T_99_ __F_O_N_T_bad__F_O_N_T_0_ __F_O_N_T___F_O_N_T_0_ __F_O_N_T_";
        assert_eq!(
            OfficeConverter::restore_fonts(input.to_owned(), &fonts),
            "__F_O_N_T_99_ __F_O_N_T_bad宋体 __F_O_N_T_宋体 __F_O_N_T_"
        );
        assert_eq!(
            OfficeConverter::restore_fonts(input.to_owned(), &HashMap::new()),
            input
        );
        assert_eq!(OfficeConverter::restore_fonts(String::new(), &fonts), "");
        assert_eq!(
            OfficeConverter::restore_fonts("普通文本".to_owned(), &fonts),
            "普通文本"
        );
    }

    #[test]
    fn font_restoration_is_nonrecursive() {
        let fonts = HashMap::from([
            ("__F_O_N_T_0_".to_owned(), "__F_O_N_T_1_".to_owned()),
            ("__F_O_N_T_1_".to_owned(), "__F_O_N_T_0_".to_owned()),
        ]);
        assert_eq!(
            OfficeConverter::restore_fonts("__F_O_N_T_0___F_O_N_T_1_".to_owned(), &fonts),
            "__F_O_N_T_1___F_O_N_T_0_"
        );
    }
    use crate::zip::{
        write::{ExtendedFileOptions, FileOptions},
        CompressionMethod, ZipArchive, ZipWriter,
    };
    use std::io::Cursor;

    #[test]
    fn configured_closure_converts_docx_content() {
        let replacement = String::from("configured text");
        let converter = |text: &str| text.replace("source", &replacement);
        let input = make_zip(&[("word/document.xml", b"<w:document>source</w:document>")]);
        let (output, count) =
            OfficeConverter::convert_bytes(&input, "docx", &converter, true).unwrap();
        assert_eq!(count, 1);
        let mut archive = ZipArchive::new(Cursor::new(output)).unwrap();
        let mut text = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "<w:document>configured text</w:document>");
    }

    fn fake_convert(input: &str) -> String {
        input.replace("汉语", "漢語")
    }

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            use std::collections::hash_map::RandomState;
            use std::hash::BuildHasher;
            loop {
                let path = std::env::temp_dir().join(format!(
                    "opencc-output-test-{:016x}",
                    RandomState::new().hash_one(std::process::id())
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("create test directory: {e}"),
                }
            }
        }

        fn assert_entries(&self, expected: usize) {
            assert_eq!(fs::read_dir(&self.0).unwrap().count(), expected);
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_test_zip(writer: &mut ZipWriter<File>) -> io::Result<()> {
        let options: FileOptions<'_, ExtendedFileOptions> = FileOptions::default();
        writer.start_file("word/document.xml", options)?;
        writer.write_all(b"converted")
    }

    #[test]
    fn path_conversion_creates_and_replaces_destination() {
        let dir = TestDirectory::new();
        let input = dir.0.join("input.docx");
        let output = dir.0.join("output.docx");
        fs::write(&input, make_zip(&[("word/document.xml", b"original")])).unwrap();
        let converter = |text: &str| text.replace("original", "converted");
        for _ in 0..2 {
            OfficeConverter::convert(
                input.to_str().unwrap(),
                output.to_str().unwrap(),
                "docx",
                &converter,
                false,
            )
            .unwrap();
            assert_eq!(
                read_zip_entry(&fs::read(&output).unwrap(), "word/document.xml"),
                "converted"
            );
            dir.assert_entries(2);
            fs::write(&output, b"old destination").unwrap();
        }
    }

    #[test]
    fn zip_generation_failure_preserves_destination_and_cleans_temp() {
        let dir = TestDirectory::new();
        let output = dir.0.join("output.docx");
        fs::write(&output, b"original").unwrap();
        let error = replace_with_temp(&output, |writer| {
            write_test_zip(writer)?;
            Err(io::Error::new(
                io::ErrorKind::Other,
                "injected write failure",
            ))
        })
        .unwrap_err();
        assert!(error.to_string().contains("injected write failure"));
        assert_eq!(fs::read(&output).unwrap(), b"original");
        dir.assert_entries(1);
    }

    #[test]
    fn invalid_temp_zip_preserves_destination_and_cleans_temp() {
        let dir = TestDirectory::new();
        let output = dir.0.join("output.docx");
        fs::write(&output, b"original").unwrap();
        let temp_path;
        {
            let (mut guard, mut file) = TempOutput::create(&output).unwrap();
            temp_path = guard.path.clone();
            file.write_all(b"invalid ZIP").unwrap();
            drop(file);
            assert!(guard.replace(&output).is_err());
            assert!(!guard.committed);
        }
        assert!(!temp_path.exists());
        assert_eq!(fs::read(&output).unwrap(), b"original");
        dir.assert_entries(1);
    }

    #[test]
    fn replacement_failure_preserves_destination_and_cleans_temp() {
        let dir = TestDirectory::new();
        let output = dir.0.join("output.docx");
        fs::create_dir(&output).unwrap();
        fs::write(output.join("original"), b"original").unwrap();
        assert!(replace_with_temp(&output, write_test_zip).is_err());
        assert_eq!(fs::read(output.join("original")).unwrap(), b"original");
        dir.assert_entries(1);
    }

    #[test]
    fn concurrent_temp_files_are_exclusive_and_owned() {
        let dir = TestDirectory::new();
        let output = dir.0.join("output.docx");
        // Keep all guards alive until every thread has allocated its file.
        let barrier = std::sync::Barrier::new(16);
        let paths = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..16)
                .map(|_| {
                    scope.spawn(|| {
                        let (guard, mut file) = TempOutput::create(&output).unwrap();
                        let path = guard.path.clone();
                        assert_eq!(path.parent(), output.parent());
                        file.write_all(path.to_str().unwrap().as_bytes()).unwrap();
                        barrier.wait();
                        assert_eq!(fs::read(&path).unwrap(), path.to_str().unwrap().as_bytes());
                        drop(file);
                        drop(guard);
                        path
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<std::collections::HashSet<_>>()
        });
        assert_eq!(paths.len(), 16);
        dir.assert_entries(0);
    }

    #[test]
    fn generation_panic_cleans_temp_and_preserves_destination() {
        let dir = TestDirectory::new();
        let output = dir.0.join("output.docx");
        fs::write(&output, b"original").unwrap();
        assert!(std::panic::catch_unwind(|| {
            let _ = replace_with_temp(&output, |_| panic!("injected panic"));
        })
        .is_err());
        assert_eq!(fs::read(&output).unwrap(), b"original");
        dir.assert_entries(1);
    }

    #[test]
    fn path_conversion_rejects_same_file() {
        let dir = TestDirectory::new();
        let input = dir.0.join("input.docx");
        let original = make_zip(&[("word/document.xml", b"original")]);
        fs::write(&input, &original).unwrap();
        let alias = dir.0.join(".").join("input.docx");
        let converter = |text: &str| text.to_owned();
        for output in [&input, &alias] {
            let result = OfficeConverter::convert(
                input.to_str().unwrap(),
                output.to_str().unwrap(),
                "docx",
                &converter,
                false,
            );
            assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidInput));
        }
        assert_eq!(fs::read(&input).unwrap(), original);
        dir.assert_entries(1);
    }

    #[cfg(windows)]
    #[test]
    fn windows_readonly_destination_is_preserved() {
        let dir = TestDirectory::new();
        let output = dir.0.join("output.docx");
        fs::write(&output, b"original").unwrap();
        let original_permissions = fs::metadata(&output).unwrap().permissions();
        let mut permissions = original_permissions.clone();
        permissions.set_readonly(true);
        fs::set_permissions(&output, permissions).unwrap();
        let result = replace_with_temp(&output, write_test_zip);
        let still_readonly = fs::metadata(&output).unwrap().permissions().readonly();
        fs::set_permissions(&output, original_permissions).unwrap();
        assert!(result.is_err());
        assert!(still_readonly);
        assert_eq!(fs::read(&output).unwrap(), b"original");
        dir.assert_entries(1);
    }

    #[cfg(windows)]
    #[test]
    fn windows_sharing_failure_preserves_destination() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TestDirectory::new();
        let output = dir.0.join("output.docx");
        fs::write(&output, b"original").unwrap();
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&output)
            .unwrap();
        assert!(replace_with_temp(&output, write_test_zip).is_err());
        assert_eq!(fs::read(&output).unwrap(), b"original");
        drop(locked);
        dir.assert_entries(1);
    }

    #[cfg(unix)]
    #[test]
    fn unix_readonly_file_can_be_replaced_without_modifying_old_inode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDirectory::new();
        let output = dir.0.join("output.docx");
        let alias = dir.0.join("old-inode");
        fs::write(&output, b"original").unwrap();
        fs::hard_link(&output, &alias).unwrap();
        fs::set_permissions(&output, fs::Permissions::from_mode(0o444)).unwrap();
        replace_with_temp(&output, write_test_zip).unwrap();
        assert_eq!(fs::read(&alias).unwrap(), b"original");
        assert_eq!(
            fs::metadata(&alias).unwrap().permissions().mode() & 0o777,
            0o444
        );
        OfficeConverter::validate_zip_file(&output).unwrap();
        dir.assert_entries(2);
    }

    fn read_zip_entry(bytes: &[u8], name: &str) -> String {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut text = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    }

    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut input_cursor = Cursor::new(Vec::<u8>::new());
        {
            let mut zip = ZipWriter::new(&mut input_cursor);
            let opts: FileOptions<'_, ExtendedFileOptions> =
                FileOptions::default().compression_method(CompressionMethod::Deflated);

            for (name, bytes) in entries {
                zip.start_file(*name, opts.clone()).unwrap();
                zip.write_all(bytes).unwrap();
            }

            zip.finish().unwrap();
        }
        input_cursor.into_inner()
    }

    #[test]
    fn test_convert_bytes_rejects_empty_input() {
        let err = OfficeConverter::convert_bytes(&[], "docx", &fake_convert, true)
            .expect_err("empty input must be rejected");

        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("must not be empty"));
    }

    #[test]
    fn test_convert_bytes_rejects_invalid_zip() {
        let err = OfficeConverter::convert_bytes(b"not a zip", "docx", &fake_convert, true)
            .expect_err("invalid ZIP input must be rejected");

        assert_ne!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn test_convert_bytes_rejects_unsupported_format() {
        let zip = make_zip(&[(
            "word/document.xml",
            "<w:document>汉语</w:document>".as_bytes(),
        )]);
        let err = OfficeConverter::convert_bytes(&zip, "pdf", &fake_convert, true)
            .expect_err("unsupported format must be rejected");

        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("Unsupported Office/EPUB format"));
    }

    #[test]
    fn test_convert_bytes_rejects_zip_with_no_target_fragments() {
        let zip = make_zip(&[("docProps/core.xml", "<root>汉语</root>".as_bytes())]);
        let err = OfficeConverter::convert_bytes(&zip, "docx", &fake_convert, true)
            .expect_err("ZIP without target XML must be rejected");

        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("No valid XML/XHTML fragments"));
    }

    #[test]
    fn test_convert_bytes_rejects_epub_without_mimetype() {
        let zip = make_zip(&[(
            "OEBPS/content.xhtml",
            "<html><body>汉语</body></html>".as_bytes(),
        )]);
        let err = OfficeConverter::convert_bytes(&zip, "epub", &fake_convert, true)
            .expect_err("EPUB without mimetype must be rejected");

        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("mimetype"));
    }
    #[test]
    fn test_convert_bytes_xlsx_inline_string_cells() {
        let mut input_cursor = Cursor::new(Vec::<u8>::new());
        {
            let mut zip = ZipWriter::new(&mut input_cursor);
            let opts: FileOptions<'_, ExtendedFileOptions> =
                FileOptions::default().compression_method(CompressionMethod::Deflated);

            zip.start_file("[Content_Types].xml", opts.clone()).unwrap();
            zip.write_all(br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>"#)
                .unwrap();

            zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
            zip.write_all("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>汉语</t></is></c></row></sheetData></worksheet>".as_bytes())
                .unwrap();

            zip.finish().unwrap();
        }

        let (out_bytes, converted_count) =
            OfficeConverter::convert_bytes(input_cursor.get_ref(), "xlsx", &fake_convert, true)
                .expect("convert_bytes failed");

        assert_eq!(converted_count, 1);

        let cursor = Cursor::new(out_bytes);
        let mut zip = ZipArchive::new(cursor).expect("Output is not a valid ZIP archive");
        let mut sheet = zip
            .by_name("xl/worksheets/sheet1.xml")
            .expect("Converted xlsx is missing xl/worksheets/sheet1.xml");
        let mut content = String::new();
        sheet.read_to_string(&mut content).unwrap();

        assert!(content.contains("漢語"));
    }

    #[test]
    fn test_convert_bytes_xlsx_formula_untouched() {
        let mut input_cursor = Cursor::new(Vec::<u8>::new());
        {
            let mut zip = ZipWriter::new(&mut input_cursor);
            let opts: FileOptions<'_, ExtendedFileOptions> =
                FileOptions::default().compression_method(CompressionMethod::Deflated);

            zip.start_file("[Content_Types].xml", opts.clone()).unwrap();
            zip.write_all(br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"></Types>"#)
                .unwrap();

            zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
            zip.write_all(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
                 <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
                 <sheetData><row r=\"1\">\
                 <c r=\"A1\" t=\"inlineStr\"><is><t>汉语</t></is></c>\
                 <c r=\"B1\"><f>CONCAT(\"汉语\", \"A\")</f></c>\
                 </row></sheetData></worksheet>"
                    .as_bytes(),
            )
            .unwrap();

            zip.finish().unwrap();
        }

        let (out_bytes, _) =
            OfficeConverter::convert_bytes(input_cursor.get_ref(), "xlsx", &fake_convert, true)
                .expect("convert_bytes failed");

        let cursor = Cursor::new(out_bytes);
        let mut zip = ZipArchive::new(cursor).expect("Output is not a valid ZIP archive");
        let mut sheet = zip
            .by_name("xl/worksheets/sheet1.xml")
            .expect("Converted xlsx is missing xl/worksheets/sheet1.xml");
        let mut content = String::new();
        sheet.read_to_string(&mut content).unwrap();

        assert!(content.contains("漢語"));
        assert!(content.contains(r#"<f>CONCAT("汉语", "A")</f>"#));
    }

    #[test]
    fn test_convert_bytes_pptx_extended_text_parts() {
        let entries: [(&str, &[u8]); 9] = [
            ("ppt/slides/slide1.xml", "<a:t>汉语</a:t>".as_bytes()),
            (
                "ppt/notesSlides/notesSlide1.xml",
                "<a:t>汉语</a:t>".as_bytes(),
            ),
            (
                "ppt/slideMasters/slideMaster1.xml",
                "<a:t>汉语</a:t>".as_bytes(),
            ),
            (
                "ppt/slideLayouts/slideLayout1.xml",
                "<a:t>汉语</a:t>".as_bytes(),
            ),
            ("ppt/comments/comment1.xml", "<a:t>汉语</a:t>".as_bytes()),
            (
                "ppt/commentAuthors.xml",
                "<p:cmAuthor name=\"汉语\"/>".as_bytes(),
            ),
            ("ppt/theme/theme1.xml", "<a:t>汉语</a:t>".as_bytes()),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                "<Relationship Target=\"汉语\"/>".as_bytes(),
            ),
            ("docProps/core.xml", "<title>汉语</title>".as_bytes()),
        ];
        let input = make_zip(&entries);

        let (out_bytes, converted_count) =
            OfficeConverter::convert_bytes(&input, "pptx", &fake_convert, true)
                .expect("convert_bytes failed");

        assert_eq!(converted_count, 6);

        let mut zip = ZipArchive::new(Cursor::new(out_bytes)).unwrap();

        for name in [
            "ppt/slides/slide1.xml",
            "ppt/notesSlides/notesSlide1.xml",
            "ppt/slideMasters/slideMaster1.xml",
            "ppt/slideLayouts/slideLayout1.xml",
            "ppt/comments/comment1.xml",
            "ppt/commentAuthors.xml",
        ] {
            let mut content = String::new();
            zip.by_name(name)
                .unwrap()
                .read_to_string(&mut content)
                .unwrap();
            assert!(
                content.contains("漢語"),
                "expected converted text in {name}"
            );
        }

        for name in [
            "ppt/theme/theme1.xml",
            "ppt/slides/_rels/slide1.xml.rels",
            "docProps/core.xml",
        ] {
            let mut content = String::new();
            zip.by_name(name)
                .unwrap()
                .read_to_string(&mut content)
                .unwrap();
            assert!(
                content.contains("汉语"),
                "expected untouched text in {name}"
            );
        }
    }

    #[test]
    fn test_pptx_comment_matching_is_precise() {
        assert!(OfficeConverter::is_target_entry(
            "pptx",
            "ppt/comments/comment1.xml"
        ));
        assert!(OfficeConverter::is_target_entry(
            "pptx",
            "ppt/commentAuthors.xml"
        ));

        assert!(!OfficeConverter::is_target_entry(
            "pptx",
            "ppt/commentary/comment1.xml"
        ));
        assert!(!OfficeConverter::is_target_entry(
            "pptx",
            "ppt/foo/commentMetadata.xml"
        ));
    }

    #[test]
    fn test_unsafe_zip_name_detection() {
        for name in [
            "../word/document.xml",
            "word/../../document.xml",
            "/word/document.xml",
            "\\word\\document.xml",
            "C:/word/document.xml",
            "C:\\word\\document.xml",
        ] {
            assert!(
                OfficeConverter::is_unsafe_zip_name(name),
                "expected unsafe ZIP entry name: {name}"
            );
        }

        for name in [
            "word/document.xml",
            "ppt/comments/comment1.xml",
            "EPUB/content.xhtml",
            "folder..name/file.xml",
        ] {
            assert!(
                !OfficeConverter::is_unsafe_zip_name(name),
                "expected safe ZIP entry name: {name}"
            );
        }
    }

    #[test]
    fn test_convert_bytes_pptx_matching_is_case_insensitive() {
        let input = make_zip(&[(
            "PPT/SLIDEMASTERS/SLIDEMASTER1.XML",
            "<a:t>汉语</a:t>".as_bytes(),
        )]);

        let (out_bytes, converted_count) =
            OfficeConverter::convert_bytes(&input, "PPTX", &fake_convert, false)
                .expect("case-insensitive PPTX conversion failed");

        assert_eq!(converted_count, 1);
        let mut zip = ZipArchive::new(Cursor::new(out_bytes)).unwrap();
        let mut content = String::new();
        zip.by_name("PPT/SLIDEMASTERS/SLIDEMASTER1.XML")
            .unwrap()
            .read_to_string(&mut content)
            .unwrap();
        assert!(content.contains("漢語"));
    }
}
