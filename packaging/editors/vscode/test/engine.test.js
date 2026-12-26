'use strict';
const assert = require('node:assert/strict');
const http = require('node:http');
const { test } = require('node:test');
const { Engine, findingPage, isOpen } = require('../engine.js');

const finding = (over) => ({ id: 'f1', title: 'A', description: 'Seen.', severity: 'low', status: 'candidate', source: 'mcp', repro: [], ...over });

async function serve(answer, run) {
  const seen = [];
  const server = http.createServer((req, res) => {
    seen.push({ url: req.url, auth: req.headers.authorization });
    const [status, body, headers = {}] = answer(req.url);
    res.writeHead(status, { 'content-type': 'application/json', ...headers }).end(JSON.stringify(body));
  });
  await new Promise((ready) => server.listen(0, '127.0.0.1', ready));
  try { await run(`http://127.0.0.1:${server.address().port}`, seen); } finally { server.close(); }
}

test('lists runs newest first, and the worst open findings of a run first', () =>
  serve((url) => url.includes('/findings')
    ? [200, { findings: [finding({ id: '1', severity: 'critical', status: 'fixed' }), finding({ id: '2' }), finding({ id: '3', severity: 'high', status: 'confirmed' })] }]
    : [200, { runs: [{ id: 'old', created_at: '2026-01-01' }, { id: 'new', created_at: '2026-02-01' }] }],
  async (address, seen) => {
    const engine = new Engine(address, 'secret');
    assert.deepEqual((await engine.runs('p/1')).map((r) => r.id), ['new', 'old']);
    assert.deepEqual((await engine.findings('p/1', 'r&1')).map((f) => f.id), ['3', '2', '1']);
    assert.deepEqual(seen, [
      { url: '/api/v1/projects/p%2F1/runs', auth: 'Bearer secret' },
      { url: '/api/v1/projects/p%2F1/findings?run_id=r%261', auth: 'Bearer secret' },
    ]);
  }));

test('says whether the engine is off, wants a token or failed', async () => {
  await assert.rejects(new Engine('http://127.0.0.1:9').projects(), { kind: 'offline' });
  await serve(() => [401, {}], (address) => assert.rejects(new Engine(address).projects(), { kind: 'refused' }));
  await serve(() => [500, {}], (address) => assert.rejects(new Engine(address).projects(), { kind: 'failed' }));
  assert.throws(() => new Engine('file:///etc/passwd'), { kind: 'offline' });
});

test('does not carry the token to another address', () =>
  serve(() => [200, { projects: [] }], (other, seen) =>
    serve(() => [302, {}, { location: other }], async (address) => {
      await assert.rejects(new Engine(address, 'secret').projects());
      assert.equal(seen.length, 0);
    })));

test('a finding page has the steps and the verdict, and leaves out what is missing', () => {
  const page = findingPage(finding({ repro: ['Pay', 'Pay again'], judge: { notes: 'Seen twice' } }));
  assert.match(page, /1\. Pay\n2\. Pay again/);
  assert.match(page, /Seen twice/);
  assert.doesNotMatch(findingPage(finding()), /Steps|Judge/);
  assert.equal(isOpen(finding({ status: 'waived' })), false);
});
