'use strict';
const assert = require('node:assert/strict');
const vscode = require('vscode');

exports.run = async () => {
  await vscode.workspace.getConfiguration('t3pt').update('apiUrl', process.env.T3PT_API, vscode.ConfigurationTarget.Global);
  const { runs } = await vscode.extensions.getExtension('t3ratech.t3rnel-power-testing').activate();
  const [project] = await runs.getChildren();
  const [run] = await runs.getChildren(project);
  const found = await runs.getChildren(run);
  assert.deepEqual(found.map((f) => f.item.label), ['Order paid twice']);
  const { command, arguments: args } = found[0].item.command;
  await vscode.commands.executeCommand(command, ...args);
  const page = vscode.window.activeTextEditor.document.getText();
  assert.match(page, /^# Order paid twice/);
  assert.match(page, /1\. Pay/);
  console.log('ok   VS Code lists the finding of a run and opens it');
};
