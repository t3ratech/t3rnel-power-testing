// Starts a real VS Code with the extension and checks that its tree shows a real engine's finding.
//   T3PT_API=http://127.0.0.1:8080 node test/editor/run.js    (needs @vscode/test-electron and a display)
'use strict';
const path = require('node:path');
const { runTests } = require('@vscode/test-electron');

runTests({
  extensionDevelopmentPath: path.resolve(__dirname, '../..'),
  extensionTestsPath: path.resolve(__dirname, 'suite.js'),
  extensionTestsEnv: { T3PT_API: process.env.T3PT_API },
  launchArgs: ['--disable-extensions'],
}).catch((err) => { console.error(err); process.exit(1); });
