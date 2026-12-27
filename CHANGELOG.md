# Changelog

All notable changes to this project will be documented in this file.

This project adheres to [Semantic Versioning](https://semver.org/).

---

## [0.1.8] - Unreleased

### Added

- Added `pdfium-helper-wasm` for client-side PDF text extraction using bundled PDFium 159.0.8152.0,
  with native-equivalent page normalization, untrusted text-overlay filtering, and CJK paragraph reflow.
- Added a reusable browser extraction bridge with lazy runtime initialization, retry support, per-page
  progress callbacks, optional page headers, cancellation between pages, and a local-file demo.
- Added custom heading regex support and validation to WASM, with Rust regex diagnostics and live
  validation in the browser demo.
- Added optional streaming EPUB, DOCX, and ODT plain-text extraction to `opencc-office-converter` v0.2.0
  via the `extractor` feature, with path and `Read + Seek` APIs, EPUB HTML5 parser fallback, and GUI-output
  regression fixtures. Exposed all three extractors to WASM for in-memory document bytes.
- Added automatic CJK input encoding detection to `opencc-rs convert` and `opencc-jieba convert`, supporting
  ASCII, UTF-8, UTF-16, UTF-32 BOMs, Big5, GB18030, and Shift-JIS. File input defaults to `auto`, stdin
  defaults to UTF-8, and BOMs are recognized for both. Undetectable files require an explicit `--in-enc`.
- Added native UTF-16LE/BE output with BOM to both CLI tools, including Unicode and CP1200/CP1201 aliases.

- Added `opencc-jieba segment --show-offsets` for cut and search modes, emitting
  escaped token text and zero-based, end-exclusive Unicode scalar and UTF-8
  byte offsets as TSV in native order after input preprocessing.

### Changed

- Extracted shared PDF page normalization, overlay filtering, and heading-pattern compilation into the core
  crate for native and WASM reuse. Restricted native Pdfium loading and embedded decoding to non-WASM targets.
- Improved shared CLI output encoding in `opencc-utils`, retaining the UTF-8 fast path for recognized aliases
  and warning when legacy encodings emit HTML numeric character references for unrepresentable characters.
- Updated `opencc-rs` and `opencc-fmmseg` to v0.13.4, and `opencc-jieba` and `opencc-jieba-rs` to v0.9.2;
  switched the latter library to its upstream Git dependency.
- Updated workspace dependencies, including `flate2` to 1.1.11 and `memchr` to 2.8, and relaxed selected
  dependency pins. Pinned `wasm-bindgen` to 0.2.117 for Rust 1.75 compatibility.

- Ported the `OpenCC` decoder refactor for embedded Pdfium, including selected `ruzstd` v0.9.1 changes and subsequent
  upstream fixes. Raised the history-window limit from 100 MiB to 128 MiB and made history allocation lazy.
- Optimized shared PDF page normalization with a single-pass implementation, reducing intermediate allocations while
  preserving byte-for-byte native and WASM output compatibility.

### Fixed

- `opencc-rs` and `opencc-jieba` now replace TXT files only after writing and flushing succeed.
  This covers text conversion, Jieba segmentation, PDF extraction, and PDF conversion.
  A failed write or rename preserves the existing file. Both CLIs also reject hard links
  that point to the input file.
- Office conversion failures now return a nonzero exit status.
- Separated input and output encoding validation in `opencc-utils` so `opencc-jieba segment --in-enc`
  accepts only labels supported by its decoder, while output retains its additional UTF-16 aliases.
- Suppressed an unused symlink-target warning in the vendored ZIP module on non-Unix/Windows targets.

- Enforced Zstandard block size limits, checked repeat-offset arithmetic, and rejected reserved sequence compression
  mode bits. Frames with missing or inaccurate content sizes remain supported within the decoder's format limits.

---

## [0.1.7] - 2026-11-18

### Changed

- Vendored the hardened ZIP 3.0.0 module from local opencc-rs in the shared Office converter, preserving Rust 1.75
  support and the configured text-conversion APIs. Updated the integration harness to use the same private source.
- Replaced external `zip` with direct support crates and pure-Rust DEFLATE (flate2 1.1.1 / miniz_oxide); removed
  Zopfli and zlib-rs from the converter dependency tree. Added dependency, attribution, and maintenance documentation.
- Added ZIP/header and all-format conversion regressions. Inconsistent headers, duplicate names, and overlapping
  indexed entries reject the package; unsafe paths remain skipped, now including drive-relative paths, ADS, and NULs.
- Replaced the `zstd` crate dependency with a vendored pure Rust decoder adapted from `ruzstd` 0.9.0 for embedded
  Pdfium binaries. The decoder is compiled only with `pdfium-embed`, removing the native Zstandard build dependency.
- Documented decoder format support and limits, artifact regeneration, and upstream MIT attribution; included the
  vendored license and notices in the package file list.
- Added crate-level Rustdoc and docs.rs metadata enabling `pdfium-embed` so embedded-loading APIs are documented.
- CLI: Optimized font placeholder restoration during Office and EPUB document conversion.
- CLI: added `-v/--version` flags.
- Update `Pdfium` native to `version 159.0.8152.0`.
- Update `opencc-fmmseg` to `v0.13.2`.

---

## [0.1.6] - 2026-09-26

### Added

- Added boolean `--detofu` to `opencc-jieba convert`, `office`, and `pdf`, applying cumulative Extension B-I fallback
  after conversion.
- Added `t2hkp`, `hk2tp`, `s2seal`, `t2seal`, `seal2s` and `seal2t` conversion configs to `opencc-rs`, aligned with
  `opencc-fmmseg` v0.13.0.
- Cli: added `-E/--norm-compat-extended` feature to opencc-rs

### Changed

- Centralized each CLI tool's normalization → conversion → optional DeTofu pipeline in `src/text_converter.rs`, shared
  by plain text, Office/EPUB content and filenames, and PDF conversion.
- Changed shared Office conversion APIs and `TextConverter::convert` to accept configured `Fn(&str) -> String`
  converters; PDF converters now accept `FnMut(&str) -> String`. Removed config/punctuation parameters, OpenCC-specific
  normalization adapters, and `PdfOptions` fields `config`, `punctuation`, and `converter_name`.
- Preserved standalone Jieba segment normalization and PDF extract-only operation without a converter or config.
- Update dictionary data.
- Update CLI tools deps.
- Optimized Reflow helper for handling unclosed dialog quote in standalone finalizer.
- Reflow: Allow commas in title headings when they appear within the first 20 characters.
- Reflow: Fixed reflow stitching when a dialog closer appears on its own line after sentence-ending punctuation.
- Update release workflow for `opencc-rs` v0.13.0 and `opencc-jieba` v0.8.1 (updated).
- Update Pdfium natives to `152.0.7961.0`.

---

## [0.1.5] - 2026-06-29

### Added

- Added `opencc-rs --custom-dict`

### Changed

- Update release workflow for `opencc-rs` v0.11.2 and `opencc-jieba` v0.8.0
- Optimized `opencc-rs` and `opencc-jieba` subcommand `office`
- Optimized `Reflow Helper` for completed standalone finalizer

---

## [0.1.4] - 2026-05-25

### Changed

- Update release workflow for `opencc-rs` v0.10.0 and `opencc-jieba` v0.7.6

---

## [0.1.3] - 2026-05-02

### Added

- Added CLI tool `opencc-jieba`

### Changed

- Update release workflow for `opencc-rs` v0.9.2 and `opencc-jieba` v0.7.5

---

## [0.1.2] - 2026-04-25

### Added

- Added `USER_GUIDE.md`, a practical Rust-facing user manual covering Pdfium loading, extraction, reflow, error
  handling,
  and common integration patterns.
- Added `PdfiumExtractError::pretty()` for richer caller-controlled CLI error rendering without requiring the library to
  print directly to stderr.
- Added `compute-pdfium-hash.ps1` to generate a root `VERSION` manifest with `version=...` plus SHA-256 entries for all
  bundled Pdfium native binaries.

### Changed

- Replaced the old public `print_error()` helper with the new `PdfiumExtractError::pretty()` display adapter so the
  library exposes formatted error information without owning console output.
- Updated `README.md` to link to the new user guide and corrected the `Typical usage` Rust example to be a complete,
  valid snippet.
- Revised `USER_GUIDE.md` Rust code samples so editor tooling can treat them as self-contained examples instead of
  incomplete fragments.
- Updated Pdfium natives to version `PDFium 148.0.7776.0`.
- Refactored `opencc-rs` Pdfium version reporting to read an explicit `version=...` manifest entry and only display the
  bundled Pdfium version when the loaded native matches the manifest SHA-256.
- `opencc-rs` now prefers a root `VERSION` manifest for portable distributions, still falls back to `pdfium/VERSION`,
  and suppresses version display for successful custom `--pdfium` loads.
- Normalized Pdfium missing-library diagnostics to use forward-slash display paths for cleaner cross-platform CLI
  messages.
- Aligned `.github/workflows/release-opencc-rs.yml` more closely with the `opencc-fmmseg` release workflow, including
  the expanded runner matrix, manylinux builds, Win7 variants, prerelease handling, and shipping `VERSION` in the
  release artifact root.
- Removed duplicated Pdfium platform-folder logic in `opencc-rs` by reusing the shared loader implementation.

### Fixed

- Fixed the Linux arm64 embedded Pdfium path/configuration type mismatch that caused build issues on that target.

---

## Unreleased - 2026-04-02

### Fixed

- Fixed XLSX conversion to also process worksheet inline strings (`t="inlineStr"`), preventing missed text conversion in
  hybrid workbooks that contain both shared strings and inline strings

### Added

* Added `PdfiumLibrary::global_with_fallbacks()` for process-global native loading with a stable shared handle and
  resolved path.
* Added regression coverage for:
    * `CHUNK_ABC.pdf` extraction output
    * `CHUNK_ABC` reflow output
    * repeated extraction through the shared loader
    * callback `page/total` progress reporting
    * a real repeated-phrase collapse case in CJK reflow
* Added focused unit tests for extraction normalization behavior:
    * preserving leading indentation when Pdfium returns it
    * preserving blank-page markers

### Changed

* Embedded `pdfium-embed` loading now prefers the cached extracted native and only decompresses on demand when needed.
* Standardized lazy initialization on the Rust standard library and removed the `once_cell` dependency.
* PDF extraction now reuses the UTF-16 page buffer across pages and avoids redundant page-text normalization work.
* CJK reflow now skips the expensive repeated-token collapse path for most ordinary tokens via a conservative precheck.
* `collapse_repeated_segments()` now has a cheaper fast path for common single-token lines.

### Notes

* Raw extraction intentionally follows Pdfium flat text behavior. It preserves Pdfium-returned line breaks and
  wrapper-added blank-page markers, but it does not reconstruct visual paragraph gaps that Pdfium itself flattens within
  a page.
* Process-global loading improves native library lifetime stability, but applications should still serialize overlapping
  extraction jobs if concurrent Pdfium use is possible.


