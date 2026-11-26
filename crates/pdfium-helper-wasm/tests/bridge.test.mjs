import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createRequire} from 'node:module';
import {fileURLToPath} from 'node:url';
import {runInNewContext} from 'node:vm';
import {test} from 'node:test';
import {createPdfiumLoader, PdfiumBridge} from '../js/pdfium_bridge.js';

const vendor = new URL('../examples/web/vendor/lib/', import.meta.url);

async function loadPdfium() {
    const config = {wasmBinary: await readFile(new URL('pdfium.wasm', vendor))};
    const source = await readFile(new URL('pdfium.js', vendor), 'utf8');
    return new Promise((resolve, reject) => {
        config.onRuntimeInitialized = () => resolve(config);
        config.onAbort = reject;
        runInNewContext(source, {
            Module: config, process, Buffer, console, TextDecoder, TextEncoder,
            require: createRequire(import.meta.url), __dirname: fileURLToPath(vendor),
            setTimeout, clearTimeout
        });
    });
}

async function loadRust() {
    const rust = await import('../examples/web/pkg/pdfium_helper_wasm.js');
    const module = await readFile(new URL('../examples/web/pkg/pdfium_helper_wasm_bg.wasm', import.meta.url));
    await rust.default({module_or_path: module});
    return rust;
}

test('lazy initialization shares pending and successful loads, and retries a failure', async () => {
    let pdfiumCalls = 0, rustCalls = 0, initializations = 0;
    const module = {_FPDF_InitLibrary: () => initializations++};
    const load = createPdfiumLoader({
        loadPdfium: () => {
            if (++pdfiumCalls === 1) throw new Error('transient');
            return module;
        },
        loadRust: () => {
            rustCalls++;
            return {};
        }
    });
    assert.equal(pdfiumCalls, 0);
    assert.equal(rustCalls, 0);
    const pending = load();
    assert.equal(pending, load());
    await assert.rejects(pending, /transient/);
    assert.equal(await load(), await load());
    assert.deepEqual([pdfiumCalls, rustCalls, initializations], [2, 1, 1]);
});

test('a failed Rust initialization keeps the successful PDFium runtime', async () => {
    let pdfiumCalls = 0, rustCalls = 0;
    const load = createPdfiumLoader({
        loadPdfium: () => {
            pdfiumCalls++;
            return {_FPDF_InitLibrary: () => {}};
        },
        loadRust: async () => {
            if (++rustCalls === 1) throw new Error('Rust initialization failed');
            return {};
        }
    });
    await assert.rejects(load(), /Rust initialization failed/);
    await load();
    assert.deepEqual([pdfiumCalls, rustCalls], [1, 2]);
});

test('blank and failed pages follow native callbacks; failures release resources', async () => {
    const heap = new ArrayBuffer(128);
    const freed = [];
    const closed = [];
    let total = 0;
    let address = 8;
    const module = {
        HEAPU8: new Uint8Array(heap), HEAPU16: new Uint16Array(heap),
        _FPDF_InitLibrary: () => {},
        _malloc: size => { const ptr = address; address += size; return ptr; },
        _free: ptr => freed.push(ptr),
        _FPDF_LoadMemDocument: () => 1,
        _FPDF_CloseDocument: id => closed.push(['doc', id]),
        _FPDF_GetPageCount: () => total,
        _FPDF_LoadPage: (_, i) => i,
        _FPDF_ClosePage: id => closed.push(['page', id]),
        _FPDFText_LoadPage: id => id < 2 ? 0 : id,
        _FPDFText_ClosePage: id => closed.push(['text', id]),
        _FPDFPage_CountObjects: () => 0
    };
    const bridge = new PdfiumBridge(module, () => assert.fail('unfiltered fallback'), () => {
        throw new Error('filter failure');
    });
    const bytes = Uint8Array.of(1, 2);
    const pages = [];
    const options = {pageHeaders: true, onPage: (...args) => pages.push(args)};
    assert.equal(await bridge.extract(bytes, options), '\n');
    assert.deepEqual(pages.splice(0), [[1, 1, '\n']]);
    total = 3;
    await assert.rejects(bridge.extract(bytes, {...options, ignoreUntrustedPdfText: true}), /page 3: filter failure/);
    assert.deepEqual(pages, [[1, 3, '\n'], [2, 3, '\n']]);
    assert.deepEqual(closed, [['doc', 1], ['page', 1], ['text', 2], ['page', 2], ['doc', 1]]);
    assert.deepEqual(freed, [8, 10]);
});

test('real WASM extraction, reflow, cancellation, and concurrent use', async () => {
    const [module, rust] = await Promise.all([loadPdfium(), loadRust()]);
    const bridge = new PdfiumBridge(module, rust.normalize_page, rust.filter_untrusted_overlay);
    const another = new PdfiumBridge(module, rust.normalize_page, rust.filter_untrusted_overlay);
    const bytes = await readFile(new URL('../../../tests/samples/untrusted_sample.pdf', import.meta.url));
    const normal = bridge.extract(bytes, {pageHeaders: true});
    await assert.rejects(another.extract(bytes), /Extraction in progress/);
    assert.match(await normal, /萌主推剧/);

    const options = {pageHeaders: true, ignoreUntrustedPdfText: true};
    const filtered = await bridge.extract(bytes, options);
    assert.doesNotMatch(filtered, /萌主推剧/);
    assert.match(filtered, /一晚上烧掉千万韩元/);
    const controller = new AbortController();
    await assert.rejects(bridge.extract(bytes, {
        ...options, signal: controller.signal, onPage: () => controller.abort()
    }), {name: 'AbortError'});
    assert.equal(await bridge.extract(bytes, options), filtered);
    await assert.rejects(bridge.extract(Uint8Array.of(1, 2, 3)), /invalid PDF format/);
    assert.equal(await bridge.extract(bytes, options), filtered);

    const document = '　　她輕輕地說：「這一段從第一頁\n\n延續到第二頁，直到她終於說完。」\n\n';
    assert.equal(rust.reflow(document, false, false).trim(), '她輕輕地說：「這一段從第一頁延續到第二頁，直到她終於說完。」');
    assert.equal(rust.reflow_with_heading_regex(document, false, false, '　 '), rust.reflow(document, false, false));
    assert.match(rust.reflow_with_heading_regex(document, false, false, '^延續'), /第一頁\n\n延續/);
    const chapter = '前文沒有結束\n第一章 山雨欲來\n後文還在繼續。';
    const builtIn = rust.reflow(chapter, false, false);
    assert.match(builtIn, /\n\n第一章 山雨欲來\n\n/);
    assert.equal(rust.reflow_with_heading_regex(chapter, false, false, '^其他標題'), builtIn);
    assert.throws(() => rust.reflow_with_heading_regex(document, false, false, '['), /Invalid heading regex/);
    assert.throws(() => rust.filter_untrusted_overlay(new Uint16Array(1), new Uint32Array(), new Float32Array()), /Invalid overlay batch/);
    assert.equal(rust.normalize_page('　𠀀\r\n\n\r後　'), '　𠀀\n\n後\n\n');
});

test('heading validation uses the same Rust syntax and errors as reflow', async () => {
    const rust = await loadRust();
    for (const pattern of ['', '　 ', '\u0085', '^\\p{Han}+', '(?i)^chapter']) {
        assert.equal(rust.validate_heading_regex(pattern), undefined);
        assert.doesNotThrow(() => rust.reflow_with_heading_regex('一章', false, false, pattern));
    }
    for (const pattern of ['[', '(?=chapter)', '(.)\\1']) {
        let reflowError;
        assert.throws(() => rust.reflow_with_heading_regex('一章', false, false, pattern), error => {
            reflowError = error.message;
            return /regex parse error/.test(reflowError);
        });
        assert.throws(() => rust.validate_heading_regex(pattern), {message: reflowError});
    }
});

if (process.env.PDFIUM_NATIVE_PARITY_DIR) {
    test('fixture extraction matches native output byte for byte', async () => {
        const [module, rust] = await Promise.all([loadPdfium(), loadRust()]);
        const bridge = new PdfiumBridge(module, rust.normalize_page, rust.filter_untrusted_overlay);
        for (const name of ['CHUNK_ABC', 'SanWenHant', 'untrusted_sample']) {
            const bytes = await readFile(new URL(`../../../tests/samples/${name}.pdf`, import.meta.url));
            for (const filtered of [false, true]) {
                const expected = await readFile(`${process.env.PDFIUM_NATIVE_PARITY_DIR}/${name}-${filtered}.txt`, 'utf8');
                assert.equal(await bridge.extract(bytes, {
                    pageHeaders: true, ignoreUntrustedPdfText: filtered
                }), expected, `${name}, filter ${filtered}`);
            }
        }
    });
}
