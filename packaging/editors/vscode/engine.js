// The engine's HTTP API, and how its answers become the tree and the finding page. No editor code here.
'use strict';

const SEVERITIES = ['critical', 'high', 'medium', 'low'];
const CLOSED = new Set(['rejected', 'fixed', 'waived', 'duplicate']);

class EngineError extends Error {
  /** @param {'offline' | 'refused' | 'failed'} kind */
  constructor(kind, message) {
    super(message);
    this.kind = kind;
  }
}

class Engine {
  constructor(address, token) {
    this.address = new URL(address);
    if (!/^https?:$/.test(this.address.protocol)) throw new EngineError('offline', 'The address must start with http:// or https://');
    this.token = token;
  }

  async get(path) {
    let res;
    try {
      res = await fetch(new URL(path, this.address), {
        headers: { accept: 'application/json', ...(this.token ? { authorization: `Bearer ${this.token}` } : {}) },
        // The token must not follow a redirect to another address.
        redirect: 'error',
        signal: AbortSignal.timeout(10_000),
      });
    } catch (err) {
      throw new EngineError('offline', `${this.address.origin} does not answer: ${err.cause?.code ?? err.message}`);
    }
    if (res.status === 401 || res.status === 403) throw new EngineError('refused', 'The engine did not accept the token');
    if (!res.ok) throw new EngineError('failed', `The engine answered ${res.status}`);
    return res.json();
  }

  async projects() {
    return (await this.get('/api/v1/projects')).projects;
  }

  /** Newest first. */
  async runs(projectId) {
    const { runs } = await this.get(`/api/v1/projects/${encodeURIComponent(projectId)}/runs`);
    return runs.sort((a, b) => b.created_at.localeCompare(a.created_at));
  }

  /** Open findings before closed ones, the worst first. */
  async findings(projectId, runId) {
    const { findings } = await this.get(`/api/v1/projects/${encodeURIComponent(projectId)}/findings?run_id=${encodeURIComponent(runId)}`);
    const rank = (f) => (CLOSED.has(f.status) ? 10 : 0) + SEVERITIES.indexOf(f.severity);
    return findings.sort((a, b) => rank(a) - rank(b) || a.title.localeCompare(b.title));
  }

  finding(id) {
    return this.get(`/api/v1/findings/${encodeURIComponent(id)}`);
  }
}

const isOpen = (finding) => !CLOSED.has(finding.status);

function findingPage(f) {
  const part = (title, lines) => (lines.length ? [`## ${title}`, '', ...lines, ''] : []);
  return [
    `# ${f.title}`, '',
    `Severity: ${f.severity}  `, `Status: ${f.status}  `, `Found by: ${f.source}  `, `ID: ${f.id}`, '',
    f.description, '',
    ...part('Steps to see it again', (f.repro ?? []).map((step, i) => `${i + 1}. ${step}`)),
    ...part('What the Judge saw', f.judge?.notes ? [f.judge.notes] : []),
  ].join('\n');
}

module.exports = { Engine, EngineError, findingPage, isOpen };
