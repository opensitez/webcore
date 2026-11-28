import { write } from './replay-context-page-support.js';
const written = await new Promise(resolve => { setTimeout(() => resolve(write()), 3); });
promise_test(async () => {
    assert_equals(written, 'module 7');
    assert_equals(await import('./replay-context-page-support.js').then(module => module.write), write);
    assert_equals(document.getElementById('module-result').textContent, written);
}, 'external module, dynamic import, top-level await, timers and native DOM');
