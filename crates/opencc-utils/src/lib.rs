mod cjk_encoding_detector;

use cjk_encoding_detector::{detect, EncodingKind};
use encoding_rs::Encoding;
use encoding_rs_io::DecodeReaderBytesBuilder;
use opencc_office_converter::OfficeConverter;
use pdfium_helper::{
    detect_platform_folder, extract_pdf_pages_with_callback_pdfium, reflow_cjk_paragraphs,
    PdfiumLibrary,
};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

pub use pdfium_helper::PdfiumExtractError;

pub fn exit_on_error(result: Result<(), Box<dyn std::error::Error>>) {
    if let Err(e) = result {
        if let Some(pe) = e.downcast_ref::<PdfiumExtractError>() {
            eprintln!("{}", pe.pretty());
        } else {
            eprintln!("Error: {e}");
        }
        std::process::exit(1);
    }
}

pub fn decode_input(buffer: &[u8], enc: &str) -> io::Result<String> {
    let encoding = resolve_input_encoding(enc)?;
    if enc.eq_ignore_ascii_case("UTF-8") {
        return Ok(String::from_utf8_lossy(buffer).into_owned());
    }

    let mut reader = DecodeReaderBytesBuilder::new()
        .encoding(Some(encoding))
        .build(buffer);

    let mut decoded = String::new();
    reader.read_to_string(&mut decoded)?;
    Ok(decoded)
}

/// Read and decode input for the plain-text convert commands.
///
/// Auto mode detects file encodings. Stdin defaults to UTF-8, with BOM
/// recognition for both files and stdin, including when an encoding is supplied.
pub fn read_convert_input(
    input: Option<&str>,
    encoding: Option<&str>,
    quiet: bool,
    prompt: &str,
) -> io::Result<String> {
    use std::io::IsTerminal;

    let label = encoding.unwrap_or("auto").trim().to_ascii_lowercase();
    let auto = label == "auto";
    let (explicit_kind, fallback_encoding) = match label.as_str() {
        "utf32" | "utf-32" | "utf32le" | "utf-32le" => {
            (EncodingKind::Utf32LeBom, encoding_rs::UTF_8)
        }
        "utf32be" | "utf-32be" => (EncodingKind::Utf32BeBom, encoding_rs::UTF_8),
        _ => {
            let label = match label.as_str() {
                "auto" => "utf-8",
                "utf16" | "utf16le" => "utf-16le",
                "utf16be" => "utf-16be",
                "shift-jis" => "shift_jis",
                _ => &label,
            };
            let encoding = Encoding::for_label(label.as_bytes()).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Unsupported encoding: {label}"),
                )
            })?;
            (EncodingKind::Unknown, encoding)
        }
    };
    let mut bytes = Vec::new();
    if let Some(path) = input {
        open_input_file(path)?.read_to_end(&mut bytes)?;
    } else {
        let stdin = io::stdin();
        if stdin.is_terminal() {
            eprintln!("{prompt}");
        }
        stdin.lock().read_to_end(&mut bytes)?;
    }

    let detect_file = auto && input.is_some() && !bytes.is_empty();
    let detected = if let Some(path) = input.filter(|_| detect_file) {
        let detected = detect(&bytes);
        if !detected.detected() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Could not determine the encoding of '{path}'. Specify it with --in-enc <encoding>."),
            ));
        }
        if !quiet {
            eprintln!("Detected input encoding: {detected}.");
        }
        detected
    } else {
        detect(&bytes[..bytes.len().min(4)])
    };

    let kind = if detected.has_bom() || detect_file {
        detected.encoding
    } else {
        explicit_kind
    };
    let bytes = &bytes[detected.bom_size..];
    let encoding = match kind {
        EncodingKind::Utf32LeBom | EncodingKind::Utf32BeBom => {
            let mut chunks = bytes.chunks_exact(4);
            let mut decoded = String::new();
            for chunk in &mut chunks {
                let word = [chunk[0], chunk[1], chunk[2], chunk[3]];
                let value = if kind == EncodingKind::Utf32LeBom {
                    u32::from_le_bytes(word)
                } else {
                    u32::from_be_bytes(word)
                };
                decoded.push(char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            if !chunks.remainder().is_empty() {
                decoded.push(char::REPLACEMENT_CHARACTER);
            }
            return Ok(decoded);
        }
        EncodingKind::Ascii | EncodingKind::Utf8 | EncodingKind::Utf8Bom => encoding_rs::UTF_8,
        EncodingKind::Utf16Le | EncodingKind::Utf16LeBom => encoding_rs::UTF_16LE,
        EncodingKind::Utf16Be | EncodingKind::Utf16BeBom => encoding_rs::UTF_16BE,
        EncodingKind::Big5 => encoding_rs::BIG5,
        EncodingKind::Gb18030 => encoding_rs::GB18030,
        EncodingKind::ShiftJis => encoding_rs::SHIFT_JIS,
        EncodingKind::Unknown => fallback_encoding,
    };
    Ok(encoding.decode_without_bom_handling(bytes).0.into_owned())
}

pub fn encode_and_write_output(
    output_str: &str,
    enc: &str,
    output: &mut dyn Write,
) -> io::Result<()> {
    // Native UTF-16 encoding with BOM.
    if let Some(big_endian) = resolve_utf16_endian(enc) {
        let encoded = encode_utf16_bytes(output_str, big_endian, true);
        return output.write_all(&encoded);
    }

    let encoding = Encoding::for_label(enc.as_bytes()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsupported output encoding: {enc}"),
        )
    })?;

    // Zero-transcoding UTF-8 fast path, including recognized aliases.
    if encoding == encoding_rs::UTF_8 {
        return output.write_all(output_str.as_bytes());
    }

    let (encoded, _, had_errors) = encoding.encode(output_str);

    if had_errors {
        eprintln!(
            "Warning: Some characters could not be represented in {enc}; \
             HTML numeric character references were emitted."
        );
    }

    output.write_all(&encoded)
}

pub fn encode_utf16_bytes(text: &str, big_endian: bool, with_bom: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len().saturating_add(2));

    if with_bom {
        bytes.extend_from_slice(if big_endian {
            &[0xFE, 0xFF]
        } else {
            &[0xFF, 0xFE]
        });
    }

    for unit in text.encode_utf16() {
        let encoded = if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        };

        bytes.extend_from_slice(&encoded);
    }

    bytes
}

/// Returns the byte order for a recognized UTF-16 encoding label.
/// Some(false) = little-endian, Some(true) = big-endian.
fn resolve_utf16_endian(enc: &str) -> Option<bool> {
    let label = enc.trim().to_ascii_lowercase().replace(['-', '_'], "");

    match label.as_str() {
        "utf16" | "utf16le" | "unicode" | "cp1200" | "1200" => Some(false),
        "utf16be" | "unicodefffe" | "cp1201" | "1201" => Some(true),
        _ => None,
    }
}

fn resolve_input_encoding(enc: &str) -> io::Result<&'static Encoding> {
    Encoding::for_label(enc.as_bytes()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsupported encoding: {enc}"),
        )
    })
}

pub fn validate_input_encoding(enc: &str) -> io::Result<()> {
    resolve_input_encoding(enc).map(|_| ())
}

pub fn validate_output_encoding(enc: &str) -> io::Result<()> {
    if resolve_utf16_endian(enc).is_some() || Encoding::for_label(enc.as_bytes()).is_some() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsupported encoding: {enc}"),
        ))
    }
}

pub fn validate_output_path<P: AsRef<Path>>(path: P) -> io::Result<()> {
    let path = path.as_ref();

    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Output path cannot be empty",
        ));
    }

    if path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Output path is a directory: {}", path.display()),
        ));
    }

    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        let metadata = std::fs::metadata(parent).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "Cannot access output directory {}: {error}",
                    parent.display()
                ),
            )
        })?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Output parent is not a directory: {}", parent.display()),
            ));
        }
    }

    Ok(())
}

pub fn validate_distinct_input_output<I: AsRef<Path>, O: AsRef<Path>>(
    input: I,
    output: O,
) -> io::Result<()> {
    let input_path = input.as_ref();
    let output_path = output.as_ref();

    // Reject the common case without touching the filesystem. Besides being
    // cheaper, this guarantees our public InvalidInput error even on platforms
    // where canonicalization can fail with a less useful OS-specific error.
    if input_path == output_path {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Input and output refer to the same file: {}",
                output_path.display()
            ),
        ));
    }

    if output_path.try_exists()? && same_file::is_same_file(input_path, output_path)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Input and output refer to the same file: {}",
                output_path.display()
            ),
        ));
    }
    Ok(())
}

struct TempOutput {
    path: std::path::PathBuf,
    committed: bool,
}

impl Drop for TempOutput {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl TempOutput {
    fn create(destination: &Path) -> io::Result<(Self, File)> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                destination.with_file_name(format!(".opencc-{}-{id}.tmp", std::process::id()));
            if path == destination {
                continue;
            }
            match File::options().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    return Ok((
                        Self {
                            path,
                            committed: false,
                        },
                        file,
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn commit(mut self, destination: &Path) -> io::Result<()> {
        std::fs::rename(&self.path, destination)?;
        self.committed = true;
        Ok(())
    }
}

/// Regular files use sibling rename (Unix rename or Windows MoveFileEx with
/// replacement, which can fail for read-only or delete-locked targets).
/// This replaces the directory entry and its metadata, not other hard links.
/// Flush and close precede publication. No file or directory sync is done
/// for power-loss durability. Devices and stdout stream directly.
pub fn write_output(
    path: Option<&Path>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let mut temp = None;
    let mut writer: Box<dyn Write> = match path {
        None => Box::new(BufWriter::new(io::stdout().lock())),
        Some(path) => {
            validate_output_path(path)?;
            let resolved;
            let destination = if path.is_symlink() {
                resolved = path.canonicalize()?;
                resolved.as_path()
            } else {
                path
            };
            let regular = match std::fs::metadata(destination) {
                Ok(meta) if meta.is_file() && meta.permissions().readonly() => {
                    return Err(io::ErrorKind::PermissionDenied.into())
                }
                Ok(meta) => meta.is_file(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                Err(error) => return Err(error),
            };
            let file = if regular {
                let (guard, file) = TempOutput::create(destination)?;
                temp = Some((guard, destination.to_owned()));
                file
            } else {
                File::options().write(true).open(destination)?
            };
            Box::new(BufWriter::new(file))
        }
    };
    write(&mut writer)?;
    writer.flush()?;
    drop(writer);
    if let Some((guard, destination)) = temp {
        guard.commit(&destination)?;
    }
    Ok(())
}

pub fn should_remove_bom(in_enc: &str, out_enc: &str) -> bool {
    in_enc.eq_ignore_ascii_case("UTF-8") && !out_enc.eq_ignore_ascii_case("UTF-8")
}

pub fn remove_utf8_bom(input: &mut Vec<u8>) {
    if input.starts_with(&[0xEF, 0xBB, 0xBF]) {
        input.drain(..3);
    }
}

pub fn normalize_line_endings(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }

    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\r' {
            if matches!(chars.peek(), Some('\n')) {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }

    out
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NormalizationMode {
    #[default]
    None,
    Compat,
    CompatExtended,
}

impl NormalizationMode {
    pub fn from_flags(compat: bool, compat_extended: bool) -> Self {
        if compat_extended {
            Self::CompatExtended
        } else if compat {
            Self::Compat
        } else {
            Self::None
        }
    }
}

pub fn normalize_with<C, E>(
    input: &str,
    mode: NormalizationMode,
    normalize_compat: C,
    normalize_compat_extended: E,
) -> Cow<'_, str>
where
    C: FnOnce(&str) -> String,
    E: FnOnce(&str) -> String,
{
    match mode {
        NormalizationMode::None => Cow::Borrowed(input),
        NormalizationMode::Compat => Cow::Owned(normalize_compat(input)),
        NormalizationMode::CompatExtended => Cow::Owned(normalize_compat_extended(input)),
    }
}

pub fn write_text_unix_newlines<P: AsRef<Path>>(path: P, s: &str) -> io::Result<()> {
    let normalized = s.replace("\r\n", "\n").replace('\r', "\n");
    write_output(Some(path.as_ref()), |writer| {
        writer.write_all(normalized.as_bytes())
    })
}

pub fn convert_office_document<F>(
    input_file: &str,
    output_file: Option<&String>,
    format: Option<&str>,
    keep_font: bool,
    convert_filename: bool,
    convert_text: F,
) -> Result<String, Box<dyn std::error::Error>>
where
    F: Fn(&str) -> String,
{
    validate_input_file(input_file)?;

    let office_extensions: HashSet<&'static str> =
        ["docx", "xlsx", "pptx", "odt", "ods", "odp", "epub"].into();

    let office_format = if let Some(f) = format {
        f.to_lowercase()
    } else {
        let ext = Path::new(input_file)
            .extension()
            .and_then(|e| e.to_str())
            .ok_or("❌  Cannot infer file extension. Please provide --format.")?
            .to_lowercase();

        if office_extensions.contains(ext.as_str()) {
            ext
        } else {
            return Err(format!(
                "❌  Unsupported Office extension: .{ext}. Please provide --format."
            )
            .into());
        }
    };

    let final_output = match output_file {
        Some(path) => {
            validate_output_path(path)?;
            let output_path = Path::new(path);

            if output_path.extension().is_none() {
                format!("{path}.{}", office_format)
            } else {
                path.clone()
            }
        }
        None => {
            let input_path = Path::new(input_file);
            let file_stem = input_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("converted");

            let parent = input_path.parent().unwrap_or_else(|| ".".as_ref());
            let final_stem = if convert_filename {
                let file_stem_converted = convert_text(file_stem);
                format!("{file_stem_converted}_converted")
            } else {
                format!("{file_stem}_converted")
            };

            parent
                .join(format!("{final_stem}.{office_format}"))
                .to_string_lossy()
                .to_string()
        }
    };
    validate_output_path(&final_output)?;
    validate_distinct_input_output(input_file, &final_output)?;

    match OfficeConverter::convert(
        input_file,
        &final_output,
        &office_format,
        &convert_text,
        keep_font,
    ) {
        Ok(result) if result.success => {
            eprintln!("{}\n📁  Output saved to: {}", result.message, final_output);
        }
        Ok(result) => {
            return Err(format!("Office document conversion failed: {}", result.message).into());
        }
        Err(e) => {
            return Err(e.into());
        }
    }

    Ok(final_output)
}

pub struct PdfOptions<'a> {
    pub input_file: &'a str,
    pub output_file: Option<&'a String>,
    pub reflow: bool,
    pub compact: bool,
    pub header: bool,
    pub ignore_untrusted_pdf_text: bool,
    pub pdfium_dir: Option<&'a String>,
}

pub fn extract_pdf(options: PdfOptions<'_>) -> Result<(), Box<dyn std::error::Error>> {
    process_pdf(options, true, None)
}

pub fn handle_pdf_with_converter<F>(
    options: PdfOptions<'_>,
    mut convert_text: F,
) -> Result<(), Box<dyn std::error::Error>>
where
    F: FnMut(&str) -> String,
{
    process_pdf(options, false, Some(&mut convert_text))
}

fn process_pdf(
    options: PdfOptions<'_>,
    extract_only: bool,
    convert_text: Option<&mut dyn FnMut(&str) -> String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let input_norm = normalize_input_path(options.input_file);
    validate_input_file(&input_norm)?;
    let input_path = Path::new(&input_norm);
    let final_output = default_pdf_output(input_path, options.output_file, extract_only);
    validate_output_path(&final_output)?;
    validate_distinct_input_output(input_path, &final_output)?;

    if extract_only {
        println!("Extracting PDF page-by-page with PDFium (extract-only): {input_norm}");
    } else {
        println!("Extracting PDF page-by-page with PDFium: {input_norm}");
    }

    let pdfium = load_pdfium(options.pdfium_dir)?;
    let mut pages: Vec<String> = Vec::new();

    extract_pdf_pages_with_callback_pdfium(
        &pdfium,
        &input_norm,
        options.header,
        options.ignore_untrusted_pdf_text,
        |page, total, text| {
            pdfium_helper::print_progress(page, total, text);
            pages.push(text.to_owned());
        },
    )?;

    pdfium_helper::print_done(pages.len() as i32);

    let mut extracted = pages.concat();

    println!(
        "Total extracted characters: {}",
        pdfium_helper::format_thousand(extracted.chars().count())
    );

    if options.reflow {
        println!("Reflowing CJK paragraphs...");
        extracted = reflow_cjk_paragraphs(&extracted, options.header, options.compact);
    }

    if extract_only {
        write_text_unix_newlines(&final_output, &extracted)?;
        eprintln!(
            "✅  PDF extracted.\n📁  Output saved to: {}",
            final_output.display()
        );
        return Ok(());
    }

    let convert_text = convert_text.expect("converter is required outside extract-only mode");
    let converted = convert_text(&extracted);
    write_text_unix_newlines(&final_output, &converted)?;

    eprintln!(
        "✅  PDF converted.\n📁  Output saved to: {}",
        final_output.display()
    );
    Ok(())
}

fn normalize_input_path(input_file: &str) -> String {
    if cfg!(windows) {
        input_file.replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR)
    } else {
        input_file.to_owned()
    }
}

fn default_pdf_output(
    input_path: &Path,
    output_file: Option<&String>,
    extract_only: bool,
) -> PathBuf {
    match output_file {
        Some(p) => PathBuf::from(p),
        None => {
            let parent = input_path.parent().unwrap_or_else(|| Path::new("."));
            let stem = input_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("input");

            let suffix = if extract_only {
                "_extracted.txt"
            } else {
                "_converted.txt"
            };
            parent.join(format!("{stem}{suffix}"))
        }
    }
}

fn load_pdfium(pdfium_dir: Option<&String>) -> Result<PdfiumLibrary, Box<dyn std::error::Error>> {
    if let Some(dir) = pdfium_dir {
        let base = Path::new(dir);

        match PdfiumLibrary::load_from_base_dir_flexible(base) {
            Ok((pdfium, lib_path)) => {
                print_loaded_pdfium(&lib_path, false);
                Ok(pdfium)
            }
            Err(e) => {
                eprintln!(
                    "Warning: failed to load Pdfium from {}: {}",
                    base.display(),
                    e
                );

                let (pdfium, lib_path) = PdfiumLibrary::load_with_fallbacks()?;
                print_loaded_pdfium(&lib_path, true);
                Ok(pdfium)
            }
        }
    } else {
        let (pdfium, lib_path) = PdfiumLibrary::load_with_fallbacks()?;
        print_loaded_pdfium(&lib_path, true);
        Ok(pdfium)
    }
}

fn print_loaded_pdfium(path: &Path, include_version: bool) {
    let display_path = path.display().to_string().replace('\\', "/");
    if include_version {
        match read_pdfium_version(path) {
            Some(version) => println!("Loaded pdfium: {} (version: {})", display_path, version),
            None => println!("Loaded pdfium: {}", display_path),
        }
    } else {
        println!("Loaded pdfium: {}", display_path);
    }
}

fn read_pdfium_version(lib_path: &Path) -> Option<String> {
    let version_path = find_pdfium_version_file(lib_path)?;
    let manifest_dir = version_path.parent()?;
    let relative_path = lib_path
        .strip_prefix(manifest_dir)
        .ok()?
        .display()
        .to_string()
        .replace('\\', "/");

    let (version, hashes) = read_pdfium_manifest(&version_path)?;
    let expected_hash = manifest_hash_candidates(&relative_path, lib_path)
        .into_iter()
        .find_map(|candidate| hashes.get(&candidate).cloned())?;
    let actual_hash = compute_sha256_hex(lib_path)?;
    if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
        return None;
    }

    Some(version)
}

fn read_pdfium_manifest(version_path: &Path) -> Option<(String, HashMap<String, String>)> {
    let contents = std::fs::read_to_string(version_path).ok()?;
    let mut version = None;
    let mut hashes = HashMap::new();

    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let (key, value) = line.split_once('=')?;
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || value.is_empty() {
            continue;
        }

        if key == "version" {
            version = Some(value.to_owned());
            continue;
        }

        let hash = value.strip_prefix("SHA256:")?.trim();
        if hash.is_empty() {
            continue;
        }

        hashes.insert(key.replace('\\', "/"), hash.to_owned());
    }

    Some((version?, hashes))
}

fn manifest_hash_candidates(lib_relative_path: &str, lib_path: &Path) -> Vec<String> {
    let mut candidates = Vec::new();
    push_unique_candidate(&mut candidates, lib_relative_path.to_owned());

    let file_name = lib_path
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.replace('\\', "/"));

    if let Some(file_name) = file_name {
        push_unique_candidate(&mut candidates, file_name.clone());

        if let Ok(platform) = detect_platform_folder() {
            push_unique_candidate(&mut candidates, format!("pdfium/{platform}/{file_name}"));
            push_unique_candidate(&mut candidates, format!("{platform}/{file_name}"));
        }
    }

    candidates
}

fn push_unique_candidate(candidates: &mut Vec<String>, candidate: String) {
    if !candidates.iter().any(|existing| existing == &candidate) {
        candidates.push(candidate);
    }
}

fn compute_sha256_hex(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 8192];

    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    Some(format!("{:X}", hasher.finalize()))
}

fn find_pdfium_version_file(lib_path: &Path) -> Option<PathBuf> {
    let ancestors: Vec<_> = lib_path.ancestors().collect();

    for ancestor in ancestors.iter().rev() {
        let candidate = ancestor.join("VERSION");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    for ancestor in ancestors.iter().rev() {
        let candidate = ancestor.join("pdfium").join("VERSION");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

pub fn open_input_file<P: AsRef<Path>>(path: P) -> io::Result<BufReader<File>> {
    let path = path.as_ref();
    validate_input_file(path)?;
    Ok(BufReader::new(File::open(path)?))
}

pub fn validate_input_file<P: AsRef<Path>>(path: P) -> io::Result<()> {
    let path = path.as_ref();

    let metadata = std::fs::metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Input file not found: {}", path.display()),
            )
        } else {
            io::Error::new(
                error.kind(),
                format!("Cannot access input file {}: {error}", path.display()),
            )
        }
    })?;

    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Input path is not a file: {}", path.display()),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_mode_uses_extended_as_the_more_specific_mode() {
        assert_eq!(
            NormalizationMode::from_flags(false, false),
            NormalizationMode::None
        );
        assert_eq!(
            NormalizationMode::from_flags(true, false),
            NormalizationMode::Compat
        );
        assert_eq!(
            NormalizationMode::from_flags(false, true),
            NormalizationMode::CompatExtended
        );
        assert_eq!(
            NormalizationMode::from_flags(true, true),
            NormalizationMode::CompatExtended
        );
    }

    #[test]
    fn normalize_with_borrows_unchanged_input_and_selects_one_normalizer() {
        let unchanged = normalize_with(
            "original",
            NormalizationMode::None,
            |_| panic!("compat normalizer should not run"),
            |_| panic!("extended normalizer should not run"),
        );
        assert!(matches!(unchanged, Cow::Borrowed("original")));

        let normalized = normalize_with(
            "input",
            NormalizationMode::Compat,
            |_| "compat".into(),
            |_| panic!("extended normalizer should not run"),
        );
        assert_eq!(normalized, "compat");
    }

    #[test]
    fn input_validation_matches_decoder_for_utf16_labels() {
        assert!(validate_input_encoding("UTF-16BE").is_ok());
        assert_eq!(decode_input(&[0, b'A'], "UTF-16BE").unwrap(), "A");

        assert!(validate_output_encoding("cp1201").is_ok());
        assert_eq!(
            validate_input_encoding("cp1201").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            decode_input(&[0, b'A'], "cp1201").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn validate_encoding_rejects_unknown_labels() {
        assert!(validate_output_encoding("UTF-8").is_ok());
        assert!(validate_output_encoding("BIG5").is_ok());
        assert_eq!(
            validate_output_encoding("definitely-not-an-encoding")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn validate_output_path_rejects_empty_directories_and_missing_parents() {
        assert_eq!(
            validate_output_path("").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );

        let temp = std::env::temp_dir();
        assert_eq!(
            validate_output_path(&temp).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );

        let missing = temp
            .join(format!(
                "opencc-utils-missing-parent-{}",
                std::process::id()
            ))
            .join("output.txt");
        assert_eq!(
            validate_output_path(missing).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn validate_distinct_input_output_rejects_the_same_file() {
        let path =
            std::env::temp_dir().join(format!("opencc-utils-same-file-{}", std::process::id()));
        std::fs::write(&path, b"test").unwrap();

        let result = validate_distinct_input_output(&path, &path);
        std::fs::remove_file(&path).unwrap();

        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn validate_distinct_input_output_accepts_existing_distinct_file() {
        let temp = std::env::temp_dir();
        let suffix = std::process::id();
        let input = temp.join(format!("opencc-utils-input-{suffix}"));
        let output = temp.join(format!("opencc-utils-output-{suffix}"));
        std::fs::write(&input, b"input").unwrap();
        std::fs::write(&output, b"old output").unwrap();

        let result = validate_distinct_input_output(&input, &output);
        std::fs::remove_file(&input).unwrap();
        std::fs::remove_file(&output).unwrap();

        assert!(result.is_ok());
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use std::fs;

    #[test]
    fn transactional_text_output() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("opencc-output-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("out");
        write_text_unix_newlines(&path, "a\r\nb\rc")?;
        assert_eq!(fs::read(&path)?, b"a\nb\nc");
        for (encoding, expected) in [
            ("UTF-16LE", &b"\xff\xfeA\0"[..]),
            ("UTF-16BE", &b"\xfe\xff\0A"[..]),
            ("UTF-8", &b"A"[..]),
        ] {
            write_output(Some(&path), |out| {
                encode_and_write_output("A", encoding, out)
            })?;
            assert_eq!(fs::read(&path)?, expected);
        }

        let alias = dir.join("alias");
        fs::hard_link(&path, &alias)?;
        assert!(validate_distinct_input_output(&path, &alias).is_err());
        fs::remove_file(&alias)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&path, &alias)?;
            assert!(validate_distinct_input_output(&path, &alias).is_err());
            fs::remove_file(&alias)?;
        }

        assert!(write_output(Some(&path), |out| {
            out.write_all(b"partial")?;
            out.flush()?;
            Err(io::Error::other("injected write failure"))
        })
        .is_err());
        assert_eq!(fs::read(&path)?, b"A");
        assert_eq!(fs::read_dir(&dir)?.count(), 1);

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let lock = File::options().read(true).share_mode(1).open(&path)?;
            assert!(write_text_unix_newlines(&path, "locked").is_err());
            drop(lock);
            let mut permissions = fs::metadata(&path)?.permissions();
            let original = permissions.clone();
            permissions.set_readonly(true);
            fs::set_permissions(&path, permissions)?;
            let result = write_text_unix_newlines(&path, "read only");
            fs::set_permissions(&path, original)?;
            assert!(result.is_err());
            assert_eq!(fs::read(&path)?, b"A");
        }

        let (guard, file) = TempOutput::create(&path)?;
        drop(file);
        assert!(guard.commit(&dir).is_err());
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        fs::remove_file(path)?;
        fs::remove_dir(dir)
    }

    #[cfg(unix)]
    #[test]
    fn device_flush_failure() {
        let full = Path::new("/dev/full");
        if full.exists() {
            assert!(write_text_unix_newlines(full, "pending").is_err());
        }
    }
}
