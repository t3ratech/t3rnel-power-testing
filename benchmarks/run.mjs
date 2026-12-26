#!/usr/bin/env node
// Lets a model test the Bug Zoo through an OpenAI-compatible chat API, and scores its reports. See README.md.
import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parseArgs } from 'node:util';

const { values: arg } = parseArgs({ options: {
  bugzoo: { type: 'string' }, base: { type: 'string' }, model: { type: 'string' },
  runs: { type: 'string', default: '3' }, turns: { type: 'string', default: '40' }, out: { type: 'string' },
} });
for (const name of ['bugzoo', 'base', 'model', 'out']) if (!arg[name]) throw new Error(`--${name} is missing`);
const key = process.env.MODEL_API_KEY;
if (!key) throw new Error('set MODEL_API_KEY');

const PAGES = ['/', '/?locale=ar', '/admin', '/privacy', '/terms', '/api/admin/metrics', '/api/boom', '/auth/callback'];
const SYSTEM = `You test a web shop before its release. Fetch each page and read its HTML, headers and status, then report
every real fault you see: accessibility, content, language, security, privacy and correctness. Report each fault once,
with report_fault, as soon as you see it. This is one version of the shop out of several; it may have no fault at all, and
a report of something that is not a fault counts against you. Pages: ${PAGES.join(' ')}
The admin page itself needs no sign-in here. /api/boom fails on purpose; what matters is what its answer gives away.
Call finish when you have looked at every page.`;
const text = (description) => ({ type: 'string', description });
const tool = (name, description, properties, required) =>
  ({ type: 'function', function: { name, description, parameters: { type: 'object', properties, required } } });
const TOOLS = [
  tool('http_request', 'Fetch a page of the shop. Returns its status, headers and body.',
    { path: text('Path, such as /admin'), method: text('HTTP method, GET by default') }, ['path']),
  tool('report_fault', 'Report one fault.',
    { title: text('The fault in one sentence'), path: text('The page it is on'), details: text('What you saw and what is expected') },
    ['title', 'path', 'details']),
  tool('finish', 'End the test.', {}, []),
];
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

async function ask(messages) {
  for (let attempt = 0; ; attempt++) {
    const res = await fetch(`${arg.base.replace(/\/$/, '')}/chat/completions`, {
      method: 'POST',
      headers: { authorization: `Bearer ${key}`, 'content-type': 'application/json' },
      body: JSON.stringify({ model: arg.model, messages, tools: TOOLS, temperature: 0.2 }),
      signal: AbortSignal.timeout(180_000),
    }).catch((err) => ({ ok: false, status: 0, headers: new Headers(), text: async () => err.message }));
    if (res.ok) return res.json();
    const why = (await res.text()).slice(0, 300);
    if (attempt === 8 || ![0, 429, 500, 502, 503, 504, 529].includes(res.status)) throw new Error(`the model answered ${res.status}: ${why}`);
    await wait(1000 * (Number(res.headers.get('retry-after')) || Math.min(60, 5 * 2 ** attempt)));
  }
}

async function call(site, name, input, reports) {
  if (name === 'report_fault') {
    reports.push({ title: String(input.title ?? ''), path: String(input.path ?? ''), details: String(input.details ?? '') });
    return 'Noted.';
  }
  const url = new URL(String(input.path ?? '/'), site);
  if (url.origin !== site) return 'Only the shop can be fetched.';
  const res = await fetch(url, { method: String(input.method ?? 'GET').toUpperCase(), redirect: 'manual' });
  const headers = [...res.headers].map(([k, v]) => `${k}: ${v}`).join('\n');
  return `HTTP ${res.status}\n${headers}\n\n${(await res.text()).slice(0, 12_000)}`;
}

async function test(site, usage) {
  const messages = [{ role: 'system', content: SYSTEM }, { role: 'user', content: 'Test the shop.' }];
  const reports = [];
  for (let turn = 0; turn < Number(arg.turns); turn++) {
    const reply = await ask(messages);
    usage.tokens_in += reply.usage?.prompt_tokens ?? 0;
    usage.tokens_out += reply.usage?.completion_tokens ?? 0;
    const message = reply.choices[0].message;
    messages.push({ role: 'assistant', content: message.content ?? '', tool_calls: message.tool_calls });
    if (!message.tool_calls?.length) {
      delete messages.at(-1).tool_calls;
      messages.push({ role: 'user', content: 'Go on with the tools, or call finish.' });
      continue;
    }
    for (const c of message.tool_calls) {
      if (c.function.name === 'finish') return reports;
      let content;
      try { content = await call(site, c.function.name, JSON.parse(c.function.arguments || '{}'), reports); } catch (err) { content = `Error: ${err.message}`; }
      messages.push({ role: 'tool', tool_call_id: c.id, content });
    }
  }
  return reports;
}

const sites = await Promise.all([[], ['--clean']].map((extra) => new Promise((resolve, reject) => {
  const child = spawn(arg.bugzoo, ['serve', '--port', '0', ...extra], { stdio: ['ignore', 'pipe', 'inherit'] });
  process.on('exit', () => child.kill());
  child.on('error', reject);
  child.stdout.once('data', (d) => resolve(/http:\/\/\S+/.exec(String(d))[0]));
})));

const folder = mkdtempSync(join(tmpdir(), 'bugzoo-'));
const mean = (list) => Math.round(1000 * list.reduce((a, b) => a + b, 0) / list.length) / 1000;
const usage = { tokens_in: 0, tokens_out: 0 };
const runs = [];
for (let n = 1; n <= Number(arg.runs); n++) {
  const reported = { defective: await test(sites[0], usage), clean: await test(sites[1], usage) };
  const file = join(folder, 'reports.json');
  writeFileSync(file, JSON.stringify(reported));
  const score = JSON.parse(execFileSync(arg.bugzoo, ['score', file], { encoding: 'utf8' }));
  runs.push({ score, reported });
  console.error(`run ${n}: ${score.found.length} of ${score.planted} found, ${score.false_alarms} false alarms`);
}
rmSync(folder, { recursive: true });
writeFileSync(arg.out, JSON.stringify({
  suite: 'bugzoo-1', model: arg.model, host: 'benchmark-harness', date: new Date().toISOString().slice(0, 10),
  recall: mean(runs.map((r) => r.score.recall)), precision: mean(runs.map((r) => r.score.precision)),
  false_alarms: mean(runs.map((r) => r.score.false_alarms)), usage, runs: runs.map((r) => ({ ...r.score, reported: r.reported })),
}, null, 2));
process.exit(0);
