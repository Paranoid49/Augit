// 执行正式请求函数，验证工作区替换和后续请求对旧应答的隔离。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync('web/src/live-data.js', 'utf8');
for (const mode of ['工作区替换', '后续请求']) test('旧 Diff 应答不能写回或返回新上下文：' + mode, async () => {
  const requests = [];
  const original = { editor: 'diff', diffMode: 'split' };
  const context = vm.createContext({ window: { __augitLive: original },
    invoke: () => new Promise(resolve => requests.push(resolve)), clearDiffBoundaryHint() {},
    diffRequestKey: JSON.stringify, diffPatchKey: JSON.stringify, findComparisonTab: () => null });
  const start = source.indexOf('async function loadDiff(');
  vm.runInContext('let diffToken=0;const diffRequests=new Map(),diffPatches=new Map();\n'
    + source.slice(start, source.indexOf('/** 关闭工作区 Diff', start)), context);
  const pending = context.loadDiff('a.txt', { force: true });
  let next;
  if (mode === '工作区替换') context.window.__augitLive = {};
  else next = context.loadDiff('a.txt', { revision: 'other', force: true });
  requests[0]({ path: 'a.txt', available: true, rows: [] });
  assert.equal(await pending, null);
  assert.equal(context.window.__augitLive.diff, undefined);
  if (next) { requests[1]({ path: 'a.txt', available: true, rows: [] }); assert.ok(await next); }
});
