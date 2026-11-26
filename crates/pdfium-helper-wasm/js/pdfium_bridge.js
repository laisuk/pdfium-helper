export class PdfiumBridge {
    constructor(module, normalizePage) {
        this.m = module; this.normalizePage = normalizePage; this.busy = false;
        module._FPDF_InitLibrary();
    }
    async extract(bytes, {pageHeaders = false, onPage = () => {}, signal} = {}) {
        if (this.busy) throw new Error('Extraction in progress');
        if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > 0x7fffffff) throw new Error('Invalid PDF length');
        this.busy = true;
        const m = this.m, chunks = [];
        let data = 0, doc = 0, buf = 0, capacity = 0;
        try {
            signal?.throwIfAborted();
            data = m._malloc(bytes.length);
            if (!data) throw new Error('PDF allocation failed');
            m.HEAPU8.set(bytes, data);
            doc = m._FPDF_LoadMemDocument(data, bytes.length, 0);
            if (!doc) throw new Error(`PDFium open failed (code ${m._FPDF_GetLastError()})`);
            const total = m._FPDF_GetPageCount(doc);
            if (total <= 0) return '\n';
            for (let i = 0; i < total; i++) {
                signal?.throwIfAborted();
                let page = 0, tp = 0, raw = '';
                try {
                    page = m._FPDF_LoadPage(doc, i);
                    if (page) tp = m._FPDFText_LoadPage(page);
                    if (tp) {
                        const count = m._FPDFText_CountChars(tp);
                        if (count > 0) {
                            const needed = (count * 2 + 1) * 2;
                            if (needed > 0x7fffffff) throw new Error('Page too large');
                            if (needed > capacity) {
                                if (buf) m._free(buf);
                                buf = 0; capacity = 0;
                                buf = m._malloc(needed);
                                if (!buf) throw new Error('Text allocation failed');
                                capacity = needed;
                            }
                            const n = m._FPDFText_GetText(tp, 0, count, buf);
                            if (n > capacity / 2) throw new Error('Invalid text length');
                            if (n > 0) {
                                const start = buf >>> 1;
                                const end = start + n - (m.HEAPU16[start+n-1] === 0 ? 1 : 0);
                                raw = new TextDecoder('utf-16le', {ignoreBOM:true}).decode(m.HEAPU16.subarray(start,end));
                            }
                        }
                    }
                } finally {
                    if (tp) m._FPDFText_ClosePage(tp);
                    if (page) m._FPDF_ClosePage(page);
                }
                const text = (pageHeaders && page && tp ? `=== [Page ${i+1}/${total}] ===\n` : '') + this.normalizePage(raw);
                chunks.push(text); onPage(i+1,total,text);
                await new Promise(resolve => setTimeout(resolve,0));
            }
            signal?.throwIfAborted();
            return chunks.join('');
        } finally {
            if (buf) m._free(buf);
            if (doc) m._FPDF_CloseDocument(doc);
            if (data) m._free(data);
            this.busy = false;
        }
    }
}
