# pdfium-helper-wasm

Extract text from PDFs in the browser with the vendored PDFium WebAssembly
runtime and apply the same page normalization, overlay filter, and CJK reflow
as the native Rust crate. The browser demo reads local files without uploading
their contents.

## Build and serve

Run these commands from the WASM crate directory.

```sh
rustup target add wasm32-unknown-unknown
wasm-pack build --target web --out-dir examples/web/pkg
python -m http.server 8000
```

Open `http://localhost:8000/examples/web/`. Serve the crate directory because
the demo imports bridge modules from `js/`. To deploy the demo to GitHub Pages
or another static host, preserve this layout under the chosen URL prefix.

```text
js/
  pdfium_bridge.js
  load_classic_pdfium.js
  heading_validation.js
examples/web/
  index.html
  app.js
  pkg/
    pdfium_helper_wasm.js
    pdfium_helper_wasm_bg.wasm
    LICENSE
  vendor/
    lib/pdfium.js
    lib/pdfium.wasm
    LICENSE
    VERSION
    licenses/
```

Serve WASM with `Content-Type: application/wasm` for streaming compilation.
Keep the package MIT license and the vendored PDFium license and third-party
notices with redistributed assets. The included PDFium build is 159.0.8152.0.
The workspace supports Rust 1.75.0 and pins `wasm-bindgen` to 0.2.117.

## Browser API

Initialize both runtimes on demand and reuse the returned bridge. This example
assumes the integration module is in `examples/web/`.

```js
import {createPdfiumLoader} from '../../js/pdfium_bridge.js';
import {loadClassicPdfium} from '../../js/load_classic_pdfium.js';

const load = createPdfiumLoader({
    loadPdfium: () => loadClassicPdfium(new URL('./vendor/lib/pdfium.js', import.meta.url)),
    loadRust: async () => {
        const rust = await import('./pkg/pdfium_helper_wasm.js');
        await rust.default();
        return rust;
    }
});

const {bridge, rust} = await load();
const controller = new AbortController();
const raw = await bridge.extract(new Uint8Array(await file.arrayBuffer()), {
    pageHeaders: false,
    ignoreUntrustedPdfText: true,
    onPage: (page, total, text) => console.log(page, total),
    signal: controller.signal
});
const text = rust.reflow_with_heading_regex(raw, false, false, '^卷[一二三]');
```

`createPdfiumLoader({loadPdfium, loadRust})` returns a function that resolves
to `{bridge, rust}`. Calls share the pending initialization and cache successful
runtimes. A rejected loader is retried on the next request. Each loader must
return its initialized runtime. `loadClassicPdfium(scriptUrl, wasmUrl?)` is the
browser adapter for the vendored classic Emscripten script. By default it
looks for `pdfium.wasm` beside the script. It isolates the script in a hidden
same-origin iframe so that a failed initialization can be retried in a fresh
realm. The adapter requires an attached document body. The extraction bridge
has no DOM dependencies. Applications with an existing PDFium runtime can
construct `new PdfiumBridge(module, normalizePage, filterOverlay?)` directly.
The bridge initializes each PDFium module once and rejects overlapping
extractions on that module.

`bridge.extract(bytes, options?)` takes a nonempty `Uint8Array` and returns
`Promise<string>`. Supported options are:

- `pageHeaders` defaults to `false`. Loaded pages can start with
  `=== [Page N/T] ===`.
- `ignoreUntrustedPdfText` defaults to `false`. It switches to page-object
  extraction and calls the Rust filter. Filtering errors reject extraction.
- `onPage(page, total, text)` is an optional synchronous progress callback.
  Page numbers start at 1. Failed page or text-page loads emit a single newline
  with no header. A document with no pages emits one `(1, 1, "\n")` callback.
- `signal` is an optional `AbortSignal`. Extraction yields to the event loop
  between pages so that cancellation can be observed. PDFium calls within an
  individual page are synchronous.

The demo sends the entire extracted document through reflow so paragraphs can
continue across page boundaries when page headers are disabled.

## Rust WASM exports

- `normalize_page(text)` applies native whole-page normalization. It preserves
  leading indentation, normalizes CRLF and CR, limits newline runs to two, and
  strips trailing whitespace. A blank page is `"\n"`. Other pages end in
  `"\n\n"`.
- `reflow(text, page_headers, compact)` applies the built-in CJK reflow.
- `reflow_with_heading_regex(text, page_headers, compact, pattern)` additionally
  recognizes headings matched by a Rust regex. A whitespace-only or empty
  pattern uses the built-in heuristics. An invalid pattern throws a JavaScript
  `Error` containing the regex diagnostic.
- `validate_heading_regex(pattern)` accepts blank patterns and checks nonblank
  patterns with the same Rust compiler as reflow. It returns normally on success
  and throws a JavaScript `Error` with the original regex diagnostic on failure.
  It requires only the Rust WASM runtime.
- `filter_untrusted_overlay(text, ends, midpoints)` returns the formatted
  filtered page. `text` is a `Uint16Array` of concatenated object text without
  PDFium terminators. `ends` is a `Uint32Array` of cumulative end offsets in
  UTF-16 units, and `midpoints` is a `Float32Array` of Y midpoints in PDF
  coordinates, one per object. Pass objects in PDFium order and use zero when
  bounds are unavailable. Empty arrays produce the blank-page marker. Invalid
  offsets or mismatched lengths throw a JavaScript `Error`.

The overlay API batches each page so JavaScript can copy directly from PDFium's
UTF-16 heap and transfer typed arrays once to Rust WASM. Rust owns bucketing,
duplicate detection, Unicode classification, and reconstruction. The filter
uses 5-point Y bands, removes eligible text repeated more than four times in a
band, and inserts line breaks across gaps of at least three buckets.
Punctuation-only and symbol-only text is retained. Like the native object path,
the filter preserves internal line endings in reconstructed text.

## Limits and tests

PDFium retains a copy of the complete input in its WASM heap until the document
closes. The bridge reuses scratch buffers within each extraction. The overlay
path uses additional page-sized batch buffers and copies the typed arrays into
a separate Rust WASM heap. Appending page outputs and reflowing the document
require additional memory proportional to the output. Browser heap or
allocation limits may be reached before the bridge's signed 32-bit input
length limit.

The package extracts existing PDF text. OCR, password entry, Office extraction,
OpenCC conversion, and worker isolation in the demo are unsupported.

After building the WASM package, run the bridge tests with Node.js 22 or later
from the crate directory.

```sh
node --test tests/bridge.test.mjs tests/heading_validation.test.mjs
```

Set `PDFIUM_NATIVE_PARITY_DIR` to a directory containing native extraction output
for `CHUNK_ABC`, `SanWenHant`, and `untrusted_sample` to include byte-for-byte
comparison. Generate each output with page headers enabled, one file per
filter setting named `<fixture>-false.txt` and `<fixture>-true.txt`.
