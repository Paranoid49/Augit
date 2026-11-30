// 执行真实队列、文件刷新与区域选择，分别控制磁盘、状态和历史响应。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync('web/src/live-data.js', 'utf8');
const part = (start, end) => source.slice(source.indexOf(start), source.indexOf(end, source.indexOf(start)));
const tick = () => new Promise(resolve => setImmediate(resolve));
function gate() { let resolve; const promise = new Promise(done => { resolve = done; }); return { promise, resolve }; }
function harness(options = {}) {
  const original = { path: 'file.txt', kind: 'Text', status: 'TextReady', editor: 'text', text: '旧内容' };
  const tab = { id: 'file', path: 'file.txt', kind: 'document', document: original, preview: true };
  const live = { root: 'D:/repo', status: { branch: 'main', files: [] }, history: { commits: [] },
    tree: [{ path: 'file.txt' }], tabs: [tab], document: original, activeTabId: 'file', ...options.live };
  const calls = { regions: [], status: 0, history: 0, references: 0, tree: 0, files: [], diff: 0, closed: [], errors: 0 };
  const context = { window: { __augitLive: live }, queueMicrotask, selectedHistoryCommit: () => null,
    loadStatus: async () => { calls.status++; await options.statusGate?.promise;
      if (options.status) live.status = options.status; if (options.recover) live.statusError = null; return live.status; },
    loadHistory: async () => { calls.history++; await options.historyGate?.promise; if (options.history) live.history = options.history; },
    loadReferences: async opts => { calls.references++; assert.equal(opts.refreshEditor, false); await options.refsGate?.promise; },
    fetchDocument: async path => { calls.files.push(path); await options.fileGate?.promise;
      if (options.failFile) throw Error('读取失败'); return { ...original, path, text: options.text ?? '新内容', ...options.payload }; },
    toLiveDocument: payload => payload, clearReportedError: () => {}, notifyErrorOnce: () => calls.errors++, describeFailure: x => x,
    syncActiveTab: () => { live.document = live.tabs.find(item => item.id === live.activeTabId)?.document; },
    closeTab: id => { calls.closed.push(id); live.tabs = live.tabs.filter(item => item.id !== id); },
    loadDiff: async (path, opts) => { calls.diff++; calls.diffOptions = opts; await options.diffGate?.promise;
      if (options.dropDiff) return null; return live.diff = { path, text: '新差异' }; },
    refreshLoadedDirectories: async () => { calls.tree++; await options.treeGate?.promise; if (options.tree) live.tree = options.tree; },
    refreshStatusRegions: (...regions) => calls.regions.push(regions), refreshCommitDetails: async () => {},
  };
  vm.createContext(context);
  vm.runInContext(fs.readFileSync('web/src/refresh-queue.js', 'utf8').replace('export function', 'function')
    + part('function buildSnapshot(status, history)', '/** 当前已应用快照')
    + part('// 三类 Git 数据分别串行刷新', 'let workspaceChangesRunning')
    + part('async function reloadChangedBackgroundDocument(', '/**\n * 稳定快照'), context);
  return { live, tab, original, calls, context,
    run: (files = ['D:/repo/file.txt'], gitMetadata = false) => context.applyWorkspaceChanges({ files, gitMetadata }) };
}

test('无关文件仍查状态和目录，同值不重绘正文或其它区域', async () => {
  const h = harness(); await h.run(['D:/repo/other.txt']); await tick();
  assert.equal(h.calls.status, 1); assert.equal(h.calls.tree, 1); assert.deepEqual(h.calls.files, []); assert.deepEqual(h.calls.regions, []);
});
test('同值纯文本仍读磁盘，但不替换模型或重绘', async () => {
  const h = harness({ text: '旧内容' }); await h.run(); await tick();
  assert.equal(h.calls.files.length, 1); assert.equal(h.tab.document, h.original); assert.deepEqual(h.calls.regions, []);
});
test('新增目录只刷新侧栏', async () => {
  const h = harness({ tree: [{ path: 'file.txt' }, { path: 'new.txt' }] }); await h.run(['D:/repo/new.txt']); await tick();
  assert.deepEqual(h.calls.regions, [['side']]);
});
for (const recover of [false, true]) test('状态变化或错误恢复更新列表但不重绘正文 ' + recover, async () => {
  const h = harness(recover ? { live: { statusError: '失败' }, recover: true }
    : { status: { branch: 'other', files: [] } });
  await h.run(['D:/repo/other.txt']); await tick();
  assert.ok(h.calls.regions.some(regions => regions.includes('statusbar')));
  assert.ok(h.calls.regions.every(regions => !regions.includes('editorContent')));
});
test('当前文件与元数据同批只登记一次状态读取，三路查询都执行', async () => {
  const h = harness(); await h.run(undefined, true); await tick();
  assert.equal(h.calls.status, 1); assert.equal(h.calls.history, 1); assert.equal(h.calls.references, 1);
  assert.equal(h.live.document.text, '新内容'); assert.equal(h.tab.preview, true);
});
test('扣住全部 Git 响应和目录枚举时正文仍先显示', async () => {
  const held = gate(); const h = harness({ statusGate: held, historyGate: held, refsGate: held, treeGate: held });
  const pending = h.run(undefined, true); await tick();
  assert.equal(h.live.document.text, '新内容'); assert.ok(h.calls.regions[0].includes('editorContent'));
  held.resolve(); await pending;
});
test('慢 Git 期间连续文件变化继续处理，Git 在途通知只补读一次', async () => {
  const held = gate(); const options = { statusGate: held, historyGate: held, refsGate: held };
  const h = harness(options); await h.run(undefined, true); options.text = '第二版'; await h.run(undefined, true);
  options.text = '第三版'; await h.run(undefined, true); await tick();
  assert.equal(h.live.document.text, '第三版'); assert.equal(h.calls.status, 1); assert.equal(h.calls.history, 1);
  held.resolve(); await tick();
  assert.equal(h.calls.status, 2); assert.equal(h.calls.history, 2); assert.equal(h.calls.references, 2);
});
test('当前 Diff 不等待其它 Git 查询，保留比较上下文', async () => {
  const held = gate(); const h = harness({ statusGate: held, historyGate: held, refsGate: held,
    live: { editor: 'diff', document: null, diff: { path: 'other.txt' }, diffParts: { revision: 'base', commit: 'abc' } } });
  await h.run(['D:/repo/other.txt'], true); await tick();
  assert.equal(h.calls.diff, 1); assert.equal(h.live.diff.text, '新差异'); assert.equal(h.calls.diffOptions.revision, 'base');
  assert.ok(h.calls.regions.some(regions => regions.includes('editorContent'))); held.resolve(); await tick();
});
test('不相关路径和仅元数据变化不请求 Diff', async () => {
  const h = harness({ live: { diff: { path: 'diff.txt' } } }); await h.run(['D:/repo/other.txt'], true); await tick();
  assert.equal(h.calls.diff, 0); assert.ok(h.calls.regions.every(regions => !regions.includes('editorContent')));
});
for (const failFile of [false, true]) test('缺失或失败后依据新状态关闭已删除文件 ' + failFile, async () => {
  const held = gate(); const h = harness({ statusGate: held, failFile, payload: { status: 'Missing' },
    status: { files: [{ path: 'file.txt', kind: 'Deleted' }] } });
  const pending = h.run(); await tick(); assert.deepEqual(h.calls.closed, []);
  held.resolve(); await pending; assert.deepEqual(h.calls.closed, ['file']);
});
for (const mode of ['切换', '关闭', '新读取', '更换工作区']) test('文件读取期间' + mode + '不抢占前台', async () => {
  const held = gate(); const h = harness({ fileGate: held }); const pending = h.run(); await tick();
  if (mode === '切换') { h.live.activeTabId = 'other'; h.live.document = { path: 'other.txt' }; }
  if (mode === '关闭') h.live.tabs = [];
  if (mode === '新读取') h.live.pendingDocument = 'other.txt';
  if (mode === '更换工作区') h.context.window.__augitLive = {};
  held.resolve(); await pending; assert.ok(h.calls.regions.every(regions => !regions.includes('editorContent')));
  if (mode === '切换' || mode === '新读取') assert.equal(h.tab.document.text, '新内容');
  else assert.equal(h.tab.document.text, '旧内容');
});
test('等待删除状态期间标签关闭后，不重复关闭或复活标签', async () => {
  const held = gate(); const h = harness({ statusGate: held, payload: { status: 'Missing' }, status: { files: [{ path: 'file.txt', kind: 'Deleted' }] } });
  const pending = h.run(); await tick(); h.live.tabs = []; held.resolve(); await pending;
  assert.deepEqual(h.calls.closed, []); assert.ok(h.calls.regions.every(regions => !regions.includes('editorContent')));
});

for (const mode of ['后台比较', '切换标签', '无差异']) test('Diff 刷新前台保护：' + mode, async () => {
  const held = gate();
  const h = harness({ diffGate: held, dropDiff: mode === '无差异',
    live: { editor: mode === '后台比较' ? 'text' : 'diff', diff: { path: 'diff.txt' } } });
  const pending = h.run(['D:/repo/diff.txt']); await tick();
  if (mode === '切换标签') { h.live.activeTabId = 'new'; h.live.editor = 'text'; }
  held.resolve(); await pending;
  assert.equal(h.calls.regions.some(regions => regions.includes('editorContent')), mode === '无差异');
});
