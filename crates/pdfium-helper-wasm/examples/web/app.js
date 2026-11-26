import {createPdfiumLoader} from '../../js/pdfium_bridge.js';
import {loadClassicPdfium} from '../../js/load_classic_pdfium.js';

import {attachHeadingValidation, createRustLoader} from '../../js/heading_validation.js';

const loadRust = createRustLoader(() => import('./pkg/pdfium_helper_wasm.js'));

const load = createPdfiumLoader({
    loadPdfium: () => loadClassicPdfium(new URL('./vendor/lib/pdfium.js', import.meta.url)),
    loadRust
});

const $ = id => document.getElementById(id);
const validation = attachHeadingValidation($('heading-pattern'), $('reflow'), $('heading-feedback'), loadRust);
let controller, filename = 'extracted.txt';
$('extract').onclick = async () => {
    const file = $('file').files[0];
    if (!file) {
        $('status').textContent = 'Choose a PDF first';
        return;
    }
    const headers = $('headers').checked, reflow = $('reflow').checked, compact = $('compact').checked;
    const headingPattern = validation.pattern();
    const ignoreUntrustedPdfText = $('ignore-untrusted').checked;
    controller = new AbortController();
    $('extract').disabled = $('save').disabled = true;
    $('cancel').disabled = false;
    $('progress').value = 0;
    $('status').textContent = 'Preparing extraction…';
    try {
        await validation.validate(headingPattern);
        controller.signal.throwIfAborted();
        const {bridge, rust} = await load();
        controller.signal.throwIfAborted();
        const raw = await bridge.extract(new Uint8Array(await file.arrayBuffer()), {
            pageHeaders: headers, ignoreUntrustedPdfText, signal: controller.signal,
            onPage: (page, total) => {
                $('progress').max = total;
                $('progress').value = page;
                $('status').textContent = `Page ${page}/${total}`;
            }
        });
        $('output').value = reflow
            ? rust.reflow_with_heading_regex(raw, headers, compact, headingPattern)
            : raw;
        filename = file.name.replace(/\.pdf$/i, '') + '.txt';
        $('save').disabled = false;
        $('status').textContent = 'Complete';
    } catch (e) {
        $('status').textContent = controller.signal.aborted ? 'Cancelled' : String(e);
    } finally {
        $('extract').disabled = false;
        $('cancel').disabled = true;
        controller = null;
    }
};
$('cancel').onclick = () => controller?.abort();
$('save').onclick = () => {
    const url = URL.createObjectURL(new Blob([$('output').value], {type: 'text/plain;charset=utf-8'}));
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
};
