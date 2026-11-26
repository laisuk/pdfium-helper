import assert from 'node:assert/strict';
import {test} from 'node:test';
import {attachHeadingValidation, createRustLoader} from '../js/heading_validation.js';

class Control extends EventTarget {
    attributes = new Map();
    dataset = {};
    value = '';
    checked = true;
    hidden = true;

    setAttribute(name, value) { this.attributes.set(name, value); }
    removeAttribute(name) { this.attributes.delete(name); }
}

const flush = () => new Promise(resolve => setImmediate(resolve));

test('debounces Rust-only validation and ignores stale and inactive patterns', async t => {
    t.mock.timers.enable({apis: ['setTimeout']});
    const heading = new Control();
    const reflow = new Control();
    const feedback = new Control();
    let provideRuntime;
    const runtime = new Promise(resolve => { provideRuntime = resolve; });
    let imports = 0;
    let inits = 0;
    const validated = [];
    const loadRust = createRustLoader(() => {
        imports++;
        return runtime;
    });
    const binding = attachHeadingValidation(heading, reflow, feedback, loadRust);
    const type = value => {
        heading.value = value;
        heading.dispatchEvent(new Event('input'));
    };

    type('[');
    t.mock.timers.tick(299);
    assert.equal(imports, 0);
    type('(?i)^chapter');
    t.mock.timers.tick(299);
    assert.equal(imports, 0);
    t.mock.timers.tick(1);
    assert.equal(imports, 1);
    type('\u0085');
    provideRuntime({
        default: async () => { inits++; },
        validate_heading_regex(pattern) {
            validated.push(pattern);
            if (pattern === '[') throw new Error('unclosed character class');
        }
    });
    await flush();
    assert.equal(feedback.hidden, true);
    assert.equal(binding.pattern(), '');

    type('[');
    const preflight = assert.rejects(binding.validate(binding.pattern()), /unclosed character class/);
    await preflight;
    t.mock.timers.tick(300);
    await flush();
    assert.equal(feedback.dataset.state, 'invalid');
    assert.match(feedback.textContent, /✗.*unclosed character class/);
    assert.equal(heading.attributes.get('aria-invalid'), 'true');

    type('^\u7b2c');
    t.mock.timers.tick(300);
    await flush();
    assert.equal(feedback.dataset.state, 'valid');
    assert.match(feedback.textContent, /✓/);
    assert.equal(heading.attributes.has('aria-invalid'), false);
    assert.equal(imports, 1);
    assert.equal(inits, 1);

    reflow.checked = false;
    reflow.dispatchEvent(new Event('change'));
    type('[');
    t.mock.timers.tick(300);
    await flush();
    assert.equal(feedback.hidden, true);
    assert.equal(binding.pattern(), '');
    assert.deepEqual(validated, ['(?i)^chapter', '[', '[', '^\u7b2c']);

    reflow.checked = true;
    reflow.dispatchEvent(new Event('change'));
    binding.dispose();
    t.mock.timers.tick(300);
    await flush();
    assert.equal(feedback.hidden, true);
    assert.equal(validated.length, 4);
});

test('Rust loading shares pending requests and retries a failed initialization', async () => {
    const rust = {default: async () => {
        if (++attempts === 1) throw new Error('WASM unavailable');
    }};
    let attempts = 0;
    const loadRust = createRustLoader(async () => rust);
    const pending = loadRust();
    assert.equal(pending, loadRust());
    await assert.rejects(pending, /WASM unavailable/);
    assert.equal(await loadRust(), rust);
    assert.equal(await loadRust(), rust);
    assert.equal(attempts, 2);
});

