#!/usr/bin/env node
// Starts the t3pt-mcp program that npm installed for this computer.
'use strict';
const { spawn } = require('node:child_process');

const name = `@t3ratech/t3pt-mcp-${process.platform}-${process.arch}`;
let program;
try {
  program = require.resolve(`${name}/bin/t3pt-mcp`);
} catch {
  console.error(`t3pt-mcp: there is no ready program for ${process.platform} ${process.arch}. It is available for Linux on x64 and arm64.\nBuild it from source: https://github.com/t3ratech/t3rnel-power-testing`);
  process.exit(1);
}
const child = spawn(program, process.argv.slice(2), { stdio: 'inherit' });
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(signal, () => child.kill(signal));
child.on('error', (err) => { console.error(`t3pt-mcp: ${err.message}`); process.exit(1); });
child.on('exit', (code, signal) => process.exit(signal ? 1 : code ?? 1));
