const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const vm = require('node:vm');

const root = path.join(__dirname, '..');
const extension = process.platform === 'win32' ? '.exe' : '';
const children = [];

function launch(file, environment, ready) {
    return new Promise((resolve, reject) => {
        const child = spawn(path.join(root, file + extension), [], {
            env: { ...process.env, ...environment },
        });
        children.push(child);
        let output = '';
        child.stdout.on('data', data => {
            output += data;
            if (output.includes(ready)) resolve();
        });
        child.stderr.on('data', data => { output += data; });
        child.on('error', reject);
        child.on('exit', code => reject(new Error(`${file} exited ${code}: ${output}`)));
    });
}

async function checkBrowserParser() {
    const html = fs.readFileSync(path.join(root, 'static/index.html'), 'utf8');
    const start = html.indexOf('\tasync function streamChat(');
    const end = html.indexOf('\n\tasync function streamWithFallback(', start);
    assert(start >= 0 && end > start, 'streamChat function not found');
    const source = html.slice(start, end).trim();
    let responseBody;
    const streamChat = vm.runInNewContext(`(${source})`, {
        TextDecoder,
        fetch: async () => ({ ok: true, body: responseBody }),
    });
    function responseFrom(text) {
        const bytes = new TextEncoder().encode(text);
        let index = 0;
        return new ReadableStream({
            pull(controller) {
                if (index === bytes.length) controller.close();
                else controller.enqueue(bytes.slice(index, ++index));
            },
        });
    }
    responseBody = responseFrom(': keepalive\r\ndata: {"choices":[{"delta":{"content":"H\u00e9"}}]}\r\n\r\ndata: {"choices":[{"delta":{"content":"llo"}}]}\n\ndata: [DONE]\n\n');
    let result = '';
    await streamChat({}, text => { result += text; });
    assert.equal(result, 'H\u00e9llo');
    responseBody = responseFrom('data: {"choices":[{"delta":{"content":"partial"}}]}\n\n');
    result = '';
    await assert.rejects(streamChat({}, text => { result += text; }), /ended before the response was complete/);
    assert.equal(result, 'partial');
    responseBody = responseFrom('data: not-json\n\n');
    await assert.rejects(streamChat({}, () => {}), /invalid streaming response/);
}

async function checkFallback() {
    const html = fs.readFileSync(path.join(root, 'static/index.html'), 'utf8');
    const start = html.indexOf('\tasync function streamWithFallback(');
    const end = html.indexOf("\n\t$('#testConnection')", start);
    assert(start >= 0 && end > start, 'streamWithFallback function not found');
    let localError;
    const calls = [];
    const streamChat = async (body, onText, endpoint) => {
        calls.push({ body, endpoint });
        if (!endpoint && localError) throw localError;
        onText(endpoint ? 'backup reply' : 'local reply');
    };
    const streamWithFallback = vm.runInNewContext(`(${html.slice(start, end).trim()})`, { streamChat });
    const local = { base_url: 'http://local/v1', model: 'local-model', messages: [{ role: 'user', content: 'hello' }] };
    const backup = { enabled: true, model: 'test-model' };
    let text = '', switched = false;
    localError = Object.assign(new Error('unavailable'), { status: 503 });
    await streamWithFallback(local, backup, value => { text += value; }, () => { switched = true; });
    assert.equal(text, 'backup reply');
    assert.equal(switched, true);
    assert.equal(calls[0].body.api_key, undefined);
    assert.equal(calls[1].endpoint, '/api/xai/chat');
    assert.equal(calls[1].body.api_key, undefined);
    assert.equal(calls[1].body.messages, local.messages);
    calls.length = 0;
    await assert.rejects(streamWithFallback(local, { ...backup, enabled: false }, () => {}, () => {}), /unavailable/);
    assert.equal(calls.length, 1);
    calls.length = 0;
    await assert.rejects(streamWithFallback(local, { ...backup, model: '' }, () => {}, () => {}), /Enter an xAI model/);
    assert.equal(calls.length, 1);
    calls.length = 0;
    localError = Object.assign(new Error('bad model'), { status: 502 });
    await assert.rejects(streamWithFallback(local, backup, () => {}, () => {}), /bad model/);
    assert.equal(calls.length, 1);
    calls.length = 0;
    localError = new Error('stream interrupted');
    await assert.rejects(streamWithFallback(local, backup, () => {}, () => {}), /stream interrupted/);
    calls.length = 0;
    localError = Object.assign(new Error('unavailable'), { status: 503 });
    await assert.rejects(streamWithFallback({ ...local, web_search: true }, backup, () => {}, () => {}), /unavailable/);
    assert.equal(calls.length, 1, 'web search must not silently fall back to xAI');
    assert.equal(calls.length, 1);
}

async function main() {
    await checkBrowserParser();
    await checkFallback();
    if (process.argv.includes('--unit')) {
        console.log('Streaming parser and xAI fallback unit checks passed.');
        return;
    }
    let upstreamResponse;
    const mock = http.createServer((request, response) => {
        let body = '';
        request.on('data', chunk => { body += chunk; });
        request.on('end', () => {
            const data = JSON.parse(body);
            if (data.model === 'error') {
                response.writeHead(503, { 'content-type': 'application/json' });
                response.end(JSON.stringify({ error: 'offline' }));
                return;
            }
            assert.equal(data.stream, true);
            response.writeHead(200, { 'content-type': 'text/event-stream' });
            response.write('data: {"choices":[{"delta":{"content":"Hello"}}]}\n\n');
            upstreamResponse = response;
        });
    });
    await new Promise((resolve, reject) => {
        mock.once('error', reject);
        mock.listen(21434, '127.0.0.1', resolve);
    });
    try {
        await launch('pi-backend/target/debug/pi-chat-backend', { OLLAMA_URL: 'http://127.0.0.1:21434', PI_CHAT_PORT: '21435' }, 'Advertising');
        await launch('target/debug/pi-chat', {}, 'Pi Chat is running');
        const send = model => fetch('http://127.0.0.1:3000/api/chat', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({ base_url: 'http://127.0.0.1:21435/v1', model, messages: [{ role: 'user', content: 'hi' }] }),
        });
        const response = await send('test');
        assert.equal(response.status, 200);
        assert.match(response.headers.get('content-type'), /text\/event-stream/);
        const reader = response.body.getReader();
        const first = await reader.read();
        assert.match(Buffer.from(first.value).toString(), /Hello/);
        upstreamResponse.end('data: {"choices":[{"delta":{"content":" world"}}]}\n\ndata: [DONE]\n\n');
        let rest = '';
        for (;;) {
            const part = await reader.read();
            if (part.done) break;
            rest += Buffer.from(part.value).toString();
        }
        assert.match(rest, / world/);
        assert.match(rest, /\[DONE\]/);
        const failure = await send('error');
        assert.equal(failure.status, 503);
        assert.match(await failure.text(), /offline/);
        console.log('Streaming checks passed: incremental relay, browser parsing, interrupted streams, and upstream errors.');
    } finally {
        children.forEach(child => child.kill());
        mock.close();
    }
}

main().catch(error => { console.error(error); process.exitCode = 1; });