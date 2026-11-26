# pdfium-helper-wasm (initial prototype)

Place this directory in `crates/pdfium-helper-wasm` and add it to the root workspace members.

The root crate currently imports native-only `libloading`. Before building, move that dependency into `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]` and gate `mod pdfium_loader`, `mod pdfium_text`, their public reexports, and `mod zstd` (including its feature gate) with `#[cfg(not(target_arch = "wasm32"))]`. Audit `utils.rs` for native-only references and gate those individually if necessary. Do not gate the CJK reflow modules. Native API remains unchanged. This root change is not included in the archive.

From this crate directory:

```sh
rustup target add wasm32-unknown-unknown
wasm-pack build --target web --out-dir examples/web/pkg
python -m http.server 8000
```

Open http://localhost:8000/examples/web/. The server root must be the crate directory, not examples/web, because the demo imports ../../js/pdfium_bridge.js.

The supplied PDFium 159.0.8152.0 assets and license notices are included under examples/web/vendor. No network upload occurs. The bridge retains PDF bytes in PDFium memory until document closure, reuses a page buffer, and yields between pages for progress and cancellation. Extraction collects the entire output for cross-page reflow; this is not bounded-memory input/output streaming. Only text-based PDFs are supported. Overlay filtering, password entry, custom heading regex, worker isolation, and native/WASM parity tests are future work. Failed page loads produce blank markers. No Rust toolchain was available in the generation environment, so compilation and browser integration remain unverified.
