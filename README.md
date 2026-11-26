# pdfium-helper

[![GitHub release](https://img.shields.io/github/v/release/laisuk/pdfium-helper?sort=semver)](https://github.com/laisuk/pdfium-helper/releases)
[![Latest Downloads](https://img.shields.io/github/downloads/laisuk/pdfium-helper/latest/total.svg)](https://github.com/laisuk/pdfium-helper/releases/latest)
[![License](https://img.shields.io/github/license/laisuk/pdfium-helper)](https://github.com/laisuk/pdfium-helper/blob/master/LICENSE)

**pdfium-helper** is an internal infrastructure crate for **PDFium** loading, **PDF text extraction**, and **CJK-aware
paragraph reflow** within this repository's toolchain.

It is designed primarily to support **`OpenCC tooling`** (such as the `opencc-rs` CLI and related bindings), with
packaging and build assumptions that are specific to this repository and its internal workflows.

This repository is public for transparency and auditability.

This crate is for internal Git-based use and is not intended for crates.io distribution.

For practical API usage, see [USER_GUIDE.md](USER_GUIDE.md).

---

## Purpose and scope

This crate exists to support a specific internal workflow:

* Extract readable text from text-embedded PDFs
* Reflow fragmented CJK text into readable paragraphs
* Feed the result into OpenCC-based conversion pipelines

It intentionally avoids broader PDF concerns such as rendering, OCR, or editing.

---

## Design goals

* Reliable text extraction from text-based PDFs
* Page-by-page extraction with callback support
* Deterministic native PDFium loading
* High-quality CJK paragraph reflow (novels / ebooks)
* Small, predictable API surface
* Easy embedding into CLI tools

### Explicit non-goals

* OCR
* PDF rendering
* Annotation or editing
* Image-based PDF support
* Stable public API guarantees

---

## Important limitation

Only text-embedded PDFs are supported.

Scanned PDFs (image-only, OCR-required, or DRM-protected image pages) will not produce usable output. If PDFium cannot
extract text from a page, the extracted text for that page is emitted as a single blank-line marker (`"\n"`) so
downstream consumers can still preserve page progress and page-boundary structure.

---

## Crate structure

```text
src/
├── pdfium_loader.rs   # Native library discovery & loading
├── pdfium_text.rs     # PDF text extraction (page-based)
├── reflow_helper.rs   # CJK paragraph reflow logic
├── zstd/              # Vendored pure Rust decoder (pdfium-embed only)
└── lib.rs
```

Each module has a single, well-defined responsibility.

---

## Native PDFium loading

All native discovery and loading logic is implemented in `pdfium_loader.rs`.

### Supported layouts

Two layouts are supported at each search location.

#### 1) Single-library layout (recommended)

```text
<dir>/pdfium.dll        (Windows)
<dir>/libpdfium.so      (Linux)
<dir>/libpdfium.dylib   (macOS)
```

This layout is ideal for portable CLI tools where the executable and the PDFium library are placed side-by-side.

#### 2) Bundled layout (multi-platform)

```text
<dir>/pdfium/<platform>/<library>
```

Example:

```text
pdfium/
  win-x64/pdfium.dll
  linux-x64/libpdfium.so
  macos-arm64/libpdfium.dylib
```

This layout allows shipping multiple platforms together.

### Optional `VERSION` manifests

For portable tools that want to report the bundled Pdfium version, a manifest may also be shipped at either:

* `<dir>/VERSION`
* `<dir>/pdfium/VERSION`

Current portable releases prefer a root `VERSION` file.

The manifest format is line-oriented and uses an explicit version field plus optional SHA-256 entries:

```text
version=148.0.7776.0
pdfium/win-x64/pdfium.dll=SHA256:...
pdfium/linux-x64/libpdfium.so=SHA256:...
```

The library loader itself does **not** require this file to load Pdfium. It is only used by downstream tools such as
`opencc-rs` for verified version display.

### Load order

The loader attempts the following locations in order:

1. `PDFIUM_LIB_DIR` environment variable
2. Directory containing the current executable
3. Current working directory
4. `CARGO_MANIFEST_DIR` (development fallback)
5. Embedded Pdfium fallback when the `pdfium-embed` feature is enabled

For each location:

* the single-library layout is tried first
* the bundled layout is tried second

The first successfully loaded library is used, and its resolved path is returned for logging and diagnostics.

### Public helpers

For long-lived applications, `PdfiumLibrary::global_with_fallbacks()` caches the first successful native load for the
lifetime of the process and returns a shared `&'static PdfiumLibrary` plus the resolved path.

`detect_platform_folder()` is also re-exported for callers that need the crate's platform folder naming convention, such
as `win-x64`, `linux-arm64`, or `macos-x64`.

This is useful for GUI backends and services because it avoids repeated native load/unload cycles. It stabilizes library
lifetime, but it does **not** make Pdfium extraction automatically safe for concurrent use.   
If your application may run overlapping extraction jobs, serialize extraction at the app layer with a `Mutex` or similar
guard.

---

## Embedded PDFium support (optional)

`pdfium-helper` supports an optional embedded-native mode, enabled via the `pdfium-embed` feature.

When this feature is enabled:

* A single platform-specific PDFium native library is embedded into the binary
* A precompressed `.zst` artifact is included at build time
* Decompression uses a vendored pure Rust decoder based on `ruzstd` 0.9.0 with selected v0.9.1 and later upstream fixes.
  Decoding requires no native Zstandard library or C compiler.
* On first actual use, the library is decompressed and written to a cache directory
* Subsequent runs try to load the cached extracted library first and only decompress again if the cache is missing or no
  longer loadable

### Enabling embedded mode

The decoder is internal and compiled only with `pdfium-embed`; Pdfium itself remains a native library.
It supports frames with or without a declared content size and allocates history lazily up to a window limit of 128 MiB.
It decodes one frame, ignores trailing input, consumes checksums without validating them, and does not support
Zstandard decoding dictionaries.
See [decoder notes](src/zstd/README.md) and [attribution](src/zstd/NOTICE.md).

Maintainers regenerate compressed binaries with `compress-pdfium.ps1`, which requires `zstd.exe` in `PATH`.
Ordinary Cargo builds use the committed artifacts and do not run the compressor.

In a downstream crate (for example, `opencc-rs`):

```toml
pdfium-helper = { path = "../pdfium-helper", features = ["pdfium-embed"] }
```

Or, if you want to re-export the feature:

```toml
[features]
pdfium-embed = ["pdfium-helper/pdfium-embed"]
```

Build with:

```bash
cargo build --release --features pdfium-embed
```

To include embedded-loading APIs in local Rustdoc (the feature also selected by the docs.rs metadata):

```bash
cargo doc -p pdfium-helper --no-deps --features pdfium-embed
```

The crate remains unpublished (`publish = false`); docs.rs metadata describes the documentation build configuration.

### Runtime behavior

* On first use (or after a PDFium version change), the embedded native is extracted to:
    * Windows: `%LOCALAPPDATA%/pdfium-helper/natives/`
    * Linux: `$XDG_CACHE_HOME/pdfium-helper/natives/` or `~/.cache/pdfium-helper/natives/`
    * macOS: `~/Library/Caches/pdfium-helper/natives/`
* The extracted filename is versioned, for example `pdfium-145.0.7616.0-win-x64.dll`
* Existing cached files are reused when they are already present and loadable

This design avoids DLL locking issues on Windows and keeps startup overhead minimal.

### Trade-offs

* Embedded mode performs one extraction write on first use per version
* Dynamic (non-embedded) mode performs no writes and loads the native directly

Users may choose the mode that best fits their deployment model.

### Note on cross-compilation

The `pdfium-embed` feature embeds a prebuilt Pdfium native library for the current target OS and architecture using
`#[cfg(target_os, target_arch)]`.

This feature is primarily intended for native builds, where the build machine architecture matches the target
architecture.

When cross-compiling, it is recommended to disable `pdfium-embed` and provide Pdfium externally instead. In such cases,
`pdfium-helper` will load Pdfium dynamically using its fallback mechanisms.

---

## PDFium binaries (dynamic mode)

If not using embedded mode, you may supply either:

* A single native library placed next to the executable
* A bundled `pdfium/` directory containing multiple platforms

This repository's portable `opencc-rs` releases now also ship a root `VERSION` manifest for verified bundled-version
reporting, but that manifest is optional for plain library loading.

If you need to source Pdfium binaries yourself, prebuilt native libraries can be obtained from the **pdfium-binaries**
project:

[https://github.com/bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries)

`pdfium-helper` will automatically detect and load the correct library at runtime.

---

## PDF text extraction

PDF text extraction is implemented in `pdfium_text.rs`.

### Characteristics

* Page-by-page extraction
* UTF-16 → UTF-8 decoding handled internally
* Callback-based API for progress reporting
* Blank pages are emitted as a single blank-line marker (`"\n"`)
* No geometry-based layout reconstruction

### Extraction contract

The current extractor intentionally follows **Pdfium flat text behavior**:

* it preserves the line breaks that `FPDFText_GetText()` actually returns
* it preserves blank-page markers added by the wrapper
* it does **not** reconstruct visual paragraph spacing or indentation that Pdfium itself flattens within a page

In other words, this is a raw Pdfium-text layer, not a layout-faithful page reconstruction layer.

### Typical usage

```rust
use pdfium_helper::{extract_pdf_pages_with_callback_pdfium, PdfiumLibrary};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (pdfium, _path) = PdfiumLibrary::load_with_fallbacks()?;
    let input_path = "document.pdf";

    extract_pdf_pages_with_callback_pdfium(&pdfium, input_path, false, false, |page, total, text| {
        println!("page {page}/{total}: {} chars", text.chars().count());
    })?;

    Ok(())
}
```

This design enables progress reporting, early cancellation, and memory-efficient streaming.

---

## CJK paragraph reflow

CJK paragraph reflow is implemented in `reflow_helper.rs`.

### Purpose

PDF text extraction often produces fragmented lines, especially for:

* Chinese novels
* Japanese ebooks
* Dialogue-heavy content

The reflow helper merges broken lines, detects paragraph boundaries, preserves dialogue punctuation, and optionally
inserts page headers or compacts whitespace.

### What reflow does NOT do

* It does not infer semantic structure
* It does not perform language detection
* It does not modify wording or meaning
* It does not reorder content

Reflow is a best-effort formatting pass, not a semantic transformation.

### Performance notes

The current implementation includes several low-risk hot-path optimizations:

* repeated-token collapse skips most ordinary tokens via a cheap precheck
* single-token lines avoid the heavier multi-token collapse pipeline
* the extraction path reuses the UTF-16 page buffer across pages

These changes are intended to preserve output behavior while improving throughput on large novels and batch conversions.

---

## Typical integration flow

```text
PDFium load
   ↓
Page-by-page text extraction
   ↓
Optional CJK paragraph reflow
   ↓
Consumer tool (OpenCC, search, export, etc.)
```

Downstream tools are responsible for encoding conversion, dictionary-based transformations, and output formatting.

---

## Configured text conversion in the CLI tools

Both tools build their engine (including custom dictionaries) and one configured text converter per conversion command.
Their `src/text_converter.rs` modules apply normalization, `OpenCC` conversion, and optional DeTofu in that order.
The same converter handles plain text, Office/EPUB content, automatically generated filenames with `-F`, and extracted
PDF text.
PDF reflow happens before the configured converter runs. `pdf --extract` bypasses engine construction and needs no
config.
Jieba `segment` uses `normalize_with(...)` before segmentation and does not use this conversion pipeline.

### Shared Office ZIP implementation

Both CLI tools use `crates/opencc-office-converter`, which now bundles a private
ZIP 3.0.0 adaptation with mandatory local/central-header consistency checks.
Malformed headers, duplicate effective names, and overlapping indexed entries
fail conversion before output replacement. Portable unsafe paths are skipped;
the filter also covers Windows drive-relative paths, alternate data streams,
and NUL bytes. Existing configured conversion APIs and font handling are unchanged.

The external `zip` dependency was replaced by `crc32fast`, `memchr`,
`indexmap =2.7.1`, and `flate2 =1.1.1` using the pure-Rust miniz_oxide backend.
The converter no longer depends on Zopfli or zlib-rs. See the
[converter README](crates/opencc-office-converter/README.md) for the dependency
tree and [ZIP vendoring notes](crates/opencc-office-converter/src/zip/VENDOR_NOTES.md)
for provenance, licensing, validation limits, and maintenance requirements.

### Shared API migration

`opencc-office-converter::TextConverter::convert` now takes only `&str` and returns `String`.
Closures implementing `Fn(&str) -> String` receive the blanket trait implementation.
Remove the `config` and `punctuation` arguments from `OfficeConverter::convert`, `convert_bytes`, and
`convert_path_stream`, and capture them in your converter instead. The remaining argument order is unchanged:

```rust,ignore
let convert_text = |text: &str| engine.convert(text, config, punctuation);
let (output, entries) = OfficeConverter::convert_bytes(&input, "docx", &convert_text, true)?;
```

`opencc_utils::convert_office_document(input, output, format, keep_font, convert_filename, convert_text)`
accepts `Fn(&str) -> String` and uses it for both filename stems and document content.
`handle_pdf_with_converter(options, convert_text)` accepts `FnMut(&str) -> String`.
`PdfOptions` no longer contains `config`, `punctuation`, or `converter_name`.
`extract_pdf(options)` remains the converter-free extraction API.
The old `normalize_and_convert_with` and `normalizing_converter` adapters have been removed;
`NormalizationMode` and `normalize_with` remain available for independent normalization.

Conversion policy belongs to the caller; the shared Office/PDF conversion infrastructure handles documents and text I/O.

---

## Development notes

* Built with the official Rust stable toolchain
* No runtime code generation
* Embedded mode performs controlled, one-time extraction only
* Shared/global loading is supported for library lifetime stability
* Applications should still serialize concurrent extraction jobs if overlapping Pdfium use is possible

---

## Platform support

* Windows (x64 / x86 / arm64)
* Linux (x64 / arm64)
* macOS (Intel / Apple Silicon)

Platform support depends on the availability of compatible PDFium native libraries.

---

## License

This project is licensed under the MIT License.

---

## Intended audience

This crate is intended for:

* OpenCC-related tools maintained in this repository
* Internal CLI packaging workflows that ship coordinated Pdfium assets
* Repository-specific PDF text extraction and CJK reflow pipelines

It is not intended as a general-purpose PDF library or a standalone public dependency.

