import {PdfiumBridge} from '../../js/pdfium_bridge.js';

const $ = id => document.getElementById(id);
let bridge, rust, controller, filename = 'extracted.txt';
try {
    rust = await import('./pkg/pdfium_helper_wasm.js');
    await rust.default();
    bridge = new PdfiumBridge(await window.pdfiumReady, rust.normalize_page);
    $('status').textContent = 'Ready';
    $('extract').disabled = false;
} catch (e) {
    $('status').textContent = String(e);
}
$('extract').onclick = async () => {
    const file = $('file').files[0];
    if (!file) {
        $('status').textContent = 'Choose a PDF first';
        return;
    }
    const headers = $('headers').checked, reflow = $('reflow').checked, compact = $('compact').checked;
    controller = new AbortController();
    $('extract').disabled = $('save').disabled = true;
    $('cancel').disabled = false;
    $('output').value = '';
    $('progress').value = 0;
    try {
        const raw = await bridge.extract(new Uint8Array(await file.arrayBuffer()), {
            pageHeaders: headers, signal: controller.signal,
            onPage: (page, total) => {
                $('progress').max = total;
                $('progress').value = page;
                $('status').textContent = `Page ${page}/${total}`;
            }
        });
        $('output').value = reflow ? rust.reflow(raw, headers, compact) : raw;
        filename = file.name.replace(/\.pdf$/i, '') + '.txt';
        $('save').disabled = false;
        $('status').textContent = 'Complete';
    } catch (e) {
        $('status').textContent = String(e);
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
