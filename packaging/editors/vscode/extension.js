'use strict';
const vscode = require('vscode');
const { Engine, findingPage, isOpen } = require('./engine.js');

const TOKEN = 't3pt.token';
const SCHEME = 't3pt-finding';
const ICONS = { critical: 'error', high: 'warning', medium: 'info', low: 'circle-outline' };
const COLOURS = { critical: 'errorForeground', high: 'list.warningForeground' };

class Runs {
  constructor(connect) {
    this.connect = connect;
    this.changed = new vscode.EventEmitter();
    this.onDidChangeTreeData = this.changed.event;
  }

  refresh() {
    this.changed.fire(undefined);
  }

  getTreeItem(node) {
    return node.item;
  }

  async getChildren(parent) {
    const state = (value) => vscode.commands.executeCommand('setContext', 't3pt.state', value);
    try {
      const engine = await this.connect();
      if (!parent) {
        const projects = await engine.projects();
        state(projects.length ? 'ready' : 'empty');
        return projects.map((p) => this.node(p.name, 'folder', p, projects.length === 1));
      }
      if (parent.of.run) return [];
      if (parent.of.projectRun) {
        const findings = await engine.findings(parent.of.project_id, parent.of.id);
        return findings.length ? findings.map((f) => this.finding(f)) : [this.node('No findings', 'pass', { run: true })];
      }
      const runs = await engine.runs(parent.of.id);
      if (!runs.length) return [this.node('No runs yet', 'circle-slash', { run: true })];
      return runs.map((r, i) => {
        const node = this.node(r.name, r.ended_at ? 'history' : 'sync', { ...r, projectRun: true }, i === 0);
        node.item.description = `${r.state}, cycle ${r.cycle} of ${r.max_cycles}`;
        return node;
      });
    } catch (err) {
      if (parent) return [this.node(err.message, 'warning', { run: true })];
      state(err.kind === 'refused' ? 'refused' : 'offline');
      return [];
    }
  }

  node(label, icon, of, open) {
    const leaf = of.run === true;
    const { None, Expanded, Collapsed } = vscode.TreeItemCollapsibleState;
    const item = new vscode.TreeItem(label, leaf ? None : open ? Expanded : Collapsed);
    item.iconPath = new vscode.ThemeIcon(icon);
    if (of.id) item.id = of.id;
    return { item, of };
  }

  finding(f) {
    const item = new vscode.TreeItem(f.title, vscode.TreeItemCollapsibleState.None);
    item.id = f.id;
    item.description = `${f.severity}, ${f.status}`;
    item.tooltip = f.description;
    item.iconPath = isOpen(f)
      ? new vscode.ThemeIcon(ICONS[f.severity] ?? 'info', COLOURS[f.severity] && new vscode.ThemeColor(COLOURS[f.severity]))
      : new vscode.ThemeIcon('check');
    item.command = { command: 't3pt.openFinding', title: 'Open finding', arguments: [f.id, f.title] };
    return { item, of: { run: true } };
  }
}

function activate(context) {
  const address = () => vscode.workspace.getConfiguration('t3pt').get('apiUrl');
  const connect = async () => new Engine(address(), await context.secrets.get(TOKEN));
  const runs = new Runs(connect);

  context.subscriptions.push(
    vscode.window.registerTreeDataProvider('t3pt.runs', runs),
    // A read-only text page: nothing in a finding can run or load anything.
    vscode.workspace.registerTextDocumentContentProvider(SCHEME, {
      provideTextDocumentContent: async (uri) => findingPage(await (await connect()).finding(uri.query)),
    }),
    vscode.commands.registerCommand('t3pt.refresh', () => runs.refresh()),
    vscode.commands.registerCommand('t3pt.openConsole', () => vscode.env.openExternal(vscode.Uri.parse(address(), true))),
    vscode.commands.registerCommand('t3pt.openSettings', () => vscode.commands.executeCommand('workbench.action.openSettings', 't3pt.apiUrl')),
    vscode.commands.registerCommand('t3pt.setToken', async () => {
      const token = await vscode.window.showInputBox({ title: 'Token of the engine', prompt: 'T3PT_API_TOKEN of your engine. Leave empty to forget it.', password: true, ignoreFocusOut: true });
      if (token === undefined) return;
      await (token.trim() ? context.secrets.store(TOKEN, token.trim()) : context.secrets.delete(TOKEN));
      runs.refresh();
    }),
    vscode.commands.registerCommand('t3pt.openFinding', async (id, title) => {
      try {
        const name = title.replace(/[^\p{L}\p{N} ._-]+/gu, ' ').trim().slice(0, 60) || 'finding';
        const page = await vscode.workspace.openTextDocument(vscode.Uri.from({ scheme: SCHEME, path: `/${name}.md`, query: id }));
        await vscode.window.showTextDocument(page, { preview: true });
      } catch (err) {
        vscode.window.showErrorMessage(`Power Testing: ${err.message}`);
      }
    }),
    vscode.workspace.onDidChangeConfiguration((e) => e.affectsConfiguration('t3pt') && runs.refresh()),
  );
  return { runs };
}

module.exports = { activate, deactivate() {} };
