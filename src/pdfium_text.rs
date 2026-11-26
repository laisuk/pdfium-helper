#![allow(non_camel_case_types)]

use crate::pdfium_loader::{PdfiumLibrary, PdfiumLoadError};
use crate::{filter_overlay_objects, normalize_pdfium_page, normalize_reconstructed_page};
use std::collections::HashMap;
use std::ffi::{c_char, c_ulong};
use std::sync::{Mutex, OnceLock};

type FPDF_DOCUMENT = *mut core::ffi::c_void;
type FPDF_PAGE = *mut core::ffi::c_void;
type FPDF_TEXTPAGE = *mut core::ffi::c_void;
// New: Get Page Object
type FPDF_PAGEOBJECT = *mut core::ffi::c_void;

macro_rules! pdfium_fn {
    (fn($($arg:ty),*) -> $ret:ty) => { extern "C" fn($($arg),*) -> $ret };
    (fn($($arg:ty),*)) => { extern "C" fn($($arg),*) };
}

// usage:
type FPDF_InitLibrary = pdfium_fn!(fn());
type FPDF_DestroyLibrary = pdfium_fn!(fn());

type FPDF_LoadDocument = pdfium_fn!(fn(*const c_char, *const c_char) -> FPDF_DOCUMENT);
type FPDF_CloseDocument = pdfium_fn!(fn(FPDF_DOCUMENT));

type FPDF_GetPageCount = pdfium_fn!(fn(FPDF_DOCUMENT) -> i32);
type FPDF_LoadPage = pdfium_fn!(fn(FPDF_DOCUMENT, i32) -> FPDF_PAGE);
type FPDF_ClosePage = pdfium_fn!(fn(FPDF_PAGE));

type FPDFText_LoadPage = pdfium_fn!(fn(FPDF_PAGE) -> FPDF_TEXTPAGE);
type FPDFText_ClosePage = pdfium_fn!(fn(FPDF_TEXTPAGE));
type FPDFText_CountChars = pdfium_fn!(fn(FPDF_TEXTPAGE) -> i32);
type FPDFText_GetText = pdfium_fn!(fn(FPDF_TEXTPAGE, i32, i32, *mut u16) -> i32);
// ✅ NEW:
type FPDF_GetLastError = pdfium_fn!(fn() -> u32);

// New:
type FPDFPage_CountObjects = pdfium_fn!(fn(FPDF_PAGE) -> i32);
type FPDFPage_GetObject = pdfium_fn!(fn(FPDF_PAGE, i32) -> FPDF_PAGEOBJECT);
type FPDFPageObj_GetType = pdfium_fn!(fn(FPDF_PAGEOBJECT) -> i32);
type FPDFPageObj_GetBounds =
    pdfium_fn!(fn(FPDF_PAGEOBJECT, *mut f32, *mut f32, *mut f32, *mut f32) -> i32);

type FPDFTextObj_GetText =
    pdfium_fn!(fn(FPDF_PAGEOBJECT, FPDF_TEXTPAGE, *mut u16, c_ulong) -> c_ulong);

#[derive(Debug, thiserror::Error)]
pub enum PdfiumExtractError {
    #[error(transparent)]
    Load(#[from] PdfiumLoadError),

    #[error("failed to open PDF")]
    LoadDocument {
        path: String,
        error: PdfiumLastError,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum PdfiumLastError {
    Success = 0,
    Unknown = 1,
    File = 2,
    Format = 3,
    Password = 4,
    Security = 5,
    Page = 6,
    Other = 0xFFFF_FFFF,
}

impl From<u32> for PdfiumLastError {
    fn from(v: u32) -> Self {
        match v {
            0 => Self::Success,
            1 => Self::Unknown,
            2 => Self::File,
            3 => Self::Format,
            4 => Self::Password,
            5 => Self::Security,
            6 => Self::Page,
            _ => Self::Other,
        }
    }
}

impl std::fmt::Display for PdfiumLastError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // short “name” only
        let name = match *self {
            PdfiumLastError::Success => "Success",
            PdfiumLastError::Unknown => "Unknown",
            PdfiumLastError::File => "File",
            PdfiumLastError::Format => "Format",
            PdfiumLastError::Password => "Password",
            PdfiumLastError::Security => "Security",
            PdfiumLastError::Page => "Page",
            PdfiumLastError::Other => "Other",
        };
        f.write_str(name)
    }
}

impl PdfiumLastError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Success => "no error reported",
            Self::Unknown => "unknown error",
            Self::File => "cannot open file (missing / permission / IO error)",
            Self::Format => "invalid or corrupted PDF format",
            Self::Password => "PDF is password protected",
            Self::Security => "PDF security handler blocked access",
            Self::Page => "page processing error",
            Self::Other => "unrecognized PDFium error code",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::File =>
                "Check the file path and permissions. Network drives may fail; try copying the PDF to a local disk.",
            Self::Password =>
                "Decrypt the PDF first or provide a password (if supported).",
            Self::Format =>
                "Try opening the PDF in a viewer; re-export or re-download if it fails.",
            _ =>
                "Run with --verbose and include PDF path + pdfium version when reporting.",
        }
    }
}

struct PrettyPdfiumExtractError<'a>(&'a PdfiumExtractError);

impl std::fmt::Display for PrettyPdfiumExtractError<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            PdfiumExtractError::LoadDocument { path, error } => {
                write!(
                    f,
                    "Error: failed to open PDF\n  Path   : {}\n  PDFium : {} - {}\n  Hint   : {}",
                    path,
                    error,
                    error.message(),
                    error.hint()
                )
            }
            other => write!(f, "Error: {other}"),
        }
    }
}

impl PdfiumExtractError {
    pub fn pretty(&self) -> impl std::fmt::Display + '_ {
        PrettyPdfiumExtractError(self)
    }
}

#[derive(Clone, Copy)]
struct PdfiumFns {
    init: FPDF_InitLibrary,
    #[allow(dead_code)]
    destroy: FPDF_DestroyLibrary,

    load_document: FPDF_LoadDocument,
    close_document: FPDF_CloseDocument,

    get_page_count: FPDF_GetPageCount,
    load_page: FPDF_LoadPage,
    close_page: FPDF_ClosePage,

    page_count_objects: FPDFPage_CountObjects,
    page_get_object: FPDFPage_GetObject,
    page_obj_get_type: FPDFPageObj_GetType,
    page_obj_get_bounds: FPDFPageObj_GetBounds,

    text_load_page: FPDFText_LoadPage,
    text_close_page: FPDFText_ClosePage,
    text_count_chars: FPDFText_CountChars,
    text_get_text: FPDFText_GetText,
    text_obj_get_text: FPDFTextObj_GetText,

    get_last_error: FPDF_GetLastError, // ✅ NEW
}

fn resolved_fns(lib: &PdfiumLibrary) -> Result<PdfiumFns, PdfiumLoadError> {
    static PDFIUM_FNS_CACHE: OnceLock<Mutex<HashMap<usize, PdfiumFns>>> = OnceLock::new();

    let key = lib as *const PdfiumLibrary as usize;
    let cache = PDFIUM_FNS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().expect("pdfium function cache poisoned");

    if let Some(fns) = guard.get(&key).copied() {
        return Ok(fns);
    }

    let fns = unsafe {
        PdfiumFns {
            init: lib.get(b"FPDF_InitLibrary\0")?,
            destroy: lib.get(b"FPDF_DestroyLibrary\0")?,
            load_document: lib.get(b"FPDF_LoadDocument\0")?,
            close_document: lib.get(b"FPDF_CloseDocument\0")?,
            get_page_count: lib.get(b"FPDF_GetPageCount\0")?,
            load_page: lib.get(b"FPDF_LoadPage\0")?,
            close_page: lib.get(b"FPDF_ClosePage\0")?,

            page_count_objects: lib.get(b"FPDFPage_CountObjects\0")?,
            page_get_object: lib.get(b"FPDFPage_GetObject\0")?,
            page_obj_get_type: lib.get(b"FPDFPageObj_GetType\0")?,
            page_obj_get_bounds: lib.get(b"FPDFPageObj_GetBounds\0")?,

            text_load_page: lib.get(b"FPDFText_LoadPage\0")?,
            text_close_page: lib.get(b"FPDFText_ClosePage\0")?,
            text_count_chars: lib.get(b"FPDFText_CountChars\0")?,
            text_get_text: lib.get(b"FPDFText_GetText\0")?,
            text_obj_get_text: lib.get(b"FPDFTextObj_GetText\0")?,

            get_last_error: lib.get(b"FPDF_GetLastError\0")?,
        }
    };
    guard.insert(key, fns);
    Ok(fns)
}

fn decode_pdfium_u16(buf: &[u16], extracted: i32) -> String {
    let text = usize::try_from(extracted)
        .ok()
        .and_then(|len| buf.get(..len))
        .unwrap_or_default();
    let text = text.strip_suffix(&[0]).unwrap_or(text);
    normalize_pdfium_page(&String::from_utf16_lossy(text))
}

fn get_text_from_text_object(
    fns: &PdfiumFns,
    text_obj: FPDF_PAGEOBJECT,
    text_page: FPDF_TEXTPAGE,
) -> String {
    let required_bytes = (fns.text_obj_get_text)(text_obj, text_page, std::ptr::null_mut(), 0);

    if required_bytes == 0 {
        return String::new();
    }

    let u16_count = (required_bytes as usize).div_ceil(2);

    if u16_count <= 1 || u16_count > 10_000_000 {
        return String::new();
    }

    let mut buf = vec![0u16; u16_count];

    let written_bytes =
        (fns.text_obj_get_text)(text_obj, text_page, buf.as_mut_ptr(), required_bytes);

    if written_bytes == 0 || written_bytes > required_bytes {
        return String::new();
    }

    let mut len = written_bytes as usize / 2;

    if len == 0 {
        return String::new();
    }

    if buf[len - 1] == 0 {
        len -= 1;
    }

    if len == 0 {
        return String::new();
    }

    String::from_utf16_lossy(&buf[..len])
}

fn extract_page_text_ignore_untrusted(
    fns: &PdfiumFns,
    page: FPDF_PAGE,
    text_page: FPDF_TEXTPAGE,
) -> String {
    const FPDF_PAGEOBJ_TEXT: i32 = 1;
    filter_overlay_objects((0..(fns.page_count_objects)(page)).filter_map(|i| {
        let obj = (fns.page_get_object)(page, i);
        if obj.is_null() || (fns.page_obj_get_type)(obj) != FPDF_PAGEOBJ_TEXT {
            return None;
        }

        let raw = get_text_from_text_object(fns, obj, text_page);
        if raw.trim().is_empty() {
            return None;
        }

        let (mut left, mut bottom, mut right, mut top) = (0.0, 0.0, 0.0, 0.0);
        let midpoint =
            if (fns.page_obj_get_bounds)(obj, &mut left, &mut bottom, &mut right, &mut top) != 0 {
                (bottom + top) * 0.5
            } else {
                0.0
            };
        Some((raw, midpoint))
    }))
}

static PDFIUM_INIT_ONCE: OnceLock<()> = OnceLock::new();

/// Page-by-page extraction with callback, same contract as Python `extract_pdf_pages_with_callback_pdfium`.
pub fn extract_pdf_pages_with_callback_pdfium<F>(
    lib: &PdfiumLibrary,
    path: &str,
    add_page_header: bool,           // ✅ new
    ignore_untrusted_pdf_text: bool, // ✅ new
    mut callback: F,
) -> Result<(), PdfiumExtractError>
where
    F: FnMut(i32, i32, &str),
{
    let fns = resolved_fns(lib)?;

    // init once per process (safer than calling init/destroy per call if you multi-call in CLI).
    PDFIUM_INIT_ONCE.get_or_init(|| (fns.init)());

    // PDFium expects a C string path (NUL-terminated). `CString::new` fails if the path contains an interior '\0'.
    let c_path =
        std::ffi::CString::new(path.as_bytes()).map_err(|_| PdfiumExtractError::LoadDocument {
            path: path.to_string(),
            error: PdfiumLastError::Unknown,
        })?;

    let doc = (fns.load_document)(c_path.as_ptr(), std::ptr::null());
    if doc.is_null() {
        let code = (fns.get_last_error)(); // FPDF_GetLastError
        return Err(PdfiumExtractError::LoadDocument {
            path: path.to_string(),
            error: PdfiumLastError::from(code),
        });
    }

    // Ensure doc closed
    struct DocGuard {
        doc: FPDF_DOCUMENT,
        close: FPDF_CloseDocument,
    }
    impl Drop for DocGuard {
        fn drop(&mut self) {
            (self.close)(self.doc)
        }
    }
    let _doc_guard = DocGuard {
        doc,
        close: fns.close_document,
    };

    let total = (fns.get_page_count)(doc);
    if total <= 0 {
        // keep behavior consistent
        callback(1, 1, "\n");
        return Ok(());
    }

    for i in 0..total {
        let page_no = i + 1;

        let page = (fns.load_page)(doc, i);
        if page.is_null() {
            callback(page_no, total, "\n");
            continue;
        }

        let text_page = (fns.text_load_page)(page);
        if text_page.is_null() {
            (fns.close_page)(page);
            callback(page_no, total, "\n");
            continue;
        }

        let out = if ignore_untrusted_pdf_text {
            normalize_reconstructed_page(&extract_page_text_ignore_untrusted(&fns, page, text_page))
        } else {
            let count = (fns.text_count_chars)(text_page);

            if count > 0 {
                let mut buf = vec![0u16; (count as usize) + 1];
                let extracted = (fns.text_get_text)(text_page, 0, count, buf.as_mut_ptr());

                decode_pdfium_u16(&buf, extracted)
            } else {
                "\n".to_owned()
            }
        };

        (fns.text_close_page)(text_page);
        (fns.close_page)(page);

        if add_page_header {
            // ✅ match C# format exactly
            let header = format!("=== [Page {page_no}/{total}] ===\n");
            let with_header = header + &out;
            callback(page_no, total, &with_header);
        } else {
            callback(page_no, total, &out);
        }
    }

    Ok(())
}

/// Convenience: extract full text by concatenating callback outputs.
pub fn extract_pdf_text_pdfium(
    lib: &PdfiumLibrary,
    path: &str,
    add_page_header: bool,
    ignore_untrusted_pdf_text: bool,
) -> Result<String, PdfiumExtractError> {
    let mut out = String::new();

    extract_pdf_pages_with_callback_pdfium(
        lib,
        path,
        add_page_header,
        ignore_untrusted_pdf_text,
        |_, _, s| out.push_str(s),
    )?;

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::decode_pdfium_u16;

    #[test]
    fn decode_pdfium_buffer() {
        let units = "　𠀀\r\n\r\r後　\0".encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            decode_pdfium_u16(&units, units.len() as i32),
            "　𠀀\n\n後\n\n"
        );
        assert_eq!(decode_pdfium_u16(&[0], 1), "\n");
        assert_eq!(decode_pdfium_u16(&[0], 0), "\n");
    }
}
