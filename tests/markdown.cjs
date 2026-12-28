const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { JSDOM } = require(process.argv[2] || 'jsdom');

const root = path.join(__dirname, '..');
const html = fs.readFileSync(path.join(root, 'static/index.html'), 'utf8');
const start = html.indexOf('\tconst escapeHtml =');
const end = html.indexOf('\n\tfunction render()', start);
assert(start >= 0 && end > start, 'Markdown renderer not found');

const dom = new JSDOM('', { runScripts: 'outside-only' });
const window = dom.window;
window.eval(fs.readFileSync(path.join(root, 'static/vendor/marked.umd.js'), 'utf8'));
window.eval(fs.readFileSync(path.join(root, 'static/vendor/purify.min.js'), 'utf8'));
window.eval(`${html.slice(start, end)}\nwindow.renderMarkdown = renderMarkdown; window.escapeHtml = escapeHtml;`);

const rendered = window.renderMarkdown('**bold**\n\n```rust\nfn main() {}\n```');
const container = window.document.createElement('div');
container.innerHTML = rendered;
assert.equal(container.querySelector('strong').textContent, 'bold');
assert.equal(container.querySelector('pre code.language-rust').textContent, 'fn main() {}\n');

container.innerHTML = window.renderMarkdown('```rust\nfn main()');
assert.equal(container.querySelector('pre code.language-rust').textContent, 'fn main()\n');

container.innerHTML = window.renderMarkdown('<script>alert(1)</script><img src=x onerror=alert(1)><svg onload=alert(1)></svg>\n\n[bad](javascript:alert(1))');
assert.equal(container.querySelector('script, img, svg, [onerror], [onload]'), null);
assert.equal(container.querySelector('a[href^="javascript:"]'), null);

delete window.marked;
assert.equal(window.renderMarkdown('<script>alert(1)</script>'), '&lt;script&gt;alert(1)&lt;/script&gt;');
assert.equal(window.escapeHtml('<b>user</b>'), '&lt;b&gt;user&lt;/b&gt;');
dom.window.close();
console.log('Markdown checks passed: code blocks, streaming fences, sanitization, and escaped fallback.');