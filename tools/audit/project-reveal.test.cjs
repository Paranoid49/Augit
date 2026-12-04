// 执行真实定位函数，覆盖按需祖先加载、失效请求及正文隔离。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync('web/src/live-data.js', 'utf8');
const start = source.indexOf('// 定位意图独立');
const end = source.indexOf('/** 列举一个目录', start);
function harness(options = {}) {
  const tab = { id: 'a', kind: 'document', path: 'docs/deep/file.txt' };
  const live = { tabs: [tab], activeTabId: 'a', document: { path: 'background.txt' }, name: 'repo' };
  const expanded = new Set();
  const calls = { reads: [], refresh: [], selected: [], focus: 0, scroll: 0, persist: 0 };
  const listings = { '': [{ path: 'docs', isDirectory: true, hasChildren: true }],
    docs: [{ path: 'docs/deep', isDirectory: true, hasChildren: true }],
    'docs/deep': [{ path: 'docs/deep/file.txt', isDirectory: false }] };
  let mounted = options.mounted !== false;
  const row = { closest: () => ({ scrollTop: 240 }), scrollIntoView: () => calls.scroll++ };
  const button = {};
  const context = { window: { __augitLive: live, clearTimeout() {} },
    document: { addEventListener() {}, querySelector: selector => selector.includes('tool-header') ? button : mounted ? row : null },
    CSS: { escape: x => x }, expandedPaths: expanded, treeListingGeneration: 0, workspaceLoadGeneration: 0,
    pendingTreeScroll: {}, pendingTreeScrollTimer: 1,
    loadChildren: async path => { calls.reads.push(path); await options.wait?.(path); return listings[path] || []; },
    buildVisibleTree: () => [], scheduleSessionPersist: () => calls.persist++, refresh: x => calls.refresh.push(x),
    selectTreeRow: (_, opts) => calls.selected.push(opts), focusTreeRow: () => calls.focus++ };
  vm.createContext(context); vm.runInContext(source.slice(start, end), context);
  return { live, tab, context, calls, listings, expanded, button, mount: () => { mounted = true; } };
}
test('只加载祖先链，展开根与父目录，不读取正文或其它子树', async () => {
  const h = harness(); await h.context.selectOpenedProjectFile();
  assert.deepEqual(h.calls.reads, ['', 'docs', 'docs/deep']);
  assert.deepEqual([...h.expanded], ['', 'docs', 'docs/deep']);
  assert.deepEqual(h.calls.refresh, ['side']);
  h.context.applyPendingProjectReveal();
  assert.equal(h.calls.selected[0].follow, false);
  assert.equal(h.calls.focus, 1); assert.equal(h.calls.scroll, 1);
  assert.equal(h.live.document.path, 'background.txt'); assert.equal(h.live.activeTabId, 'a');
  h.context.applyPendingProjectReveal(); assert.equal(h.calls.focus, 1);
});
test('目标行分帧挂载之后才消费定位', async () => {
  const h = harness({ mounted: false }); await h.context.selectOpenedProjectFile();
  h.context.applyPendingProjectReveal(); assert.equal(h.calls.focus, 0);
  h.mount(); h.context.applyPendingProjectReveal(); assert.equal(h.calls.focus, 1);
});
test('目标旧节点存在也必须等待分帧排序结束', async () => {
  const h = harness(); await h.context.selectOpenedProjectFile();
  vm.runInContext('projectTreePatchPending = true', h.context);
  h.context.applyPendingProjectReveal(); assert.equal(h.calls.focus, 0);
  vm.runInContext('projectTreePatchPending = false', h.context);
  h.context.applyPendingProjectReveal(); assert.equal(h.calls.focus, 1);
});
for (const kind of ['document', 'comparison']) test(`使用前台${kind}路径，而非后台文档`, async () => {
  const h = harness(); h.tab.kind = kind;
  await h.context.selectOpenedProjectFile(); assert.equal(h.calls.reads.at(-1), 'docs/deep');
});
for (const path of ['', '../a', '/a', 'D:/a', 'docs/../a', '.git/config', 'docs//a']) {
  test(`拒绝非项目路径 ${path}`, async () => {
    const h = harness(); h.tab.path = path; await h.context.selectOpenedProjectFile();
    assert.equal(h.calls.reads.length, 0);
  });
}
test('没有活动标签时禁用，不回退后台文档', () => {
  const h = harness(); h.live.activeTabId = null; h.context.updateProjectRevealButton();
  assert.equal(h.button.disabled, true);
  h.live.activeTabId = 'a'; h.context.updateProjectRevealButton(); assert.equal(h.button.disabled, false);
});
for (const change of ['cancel', 'tab', 'workspace', 'listing']) test(`在途请求失效 ${change}`, async () => {
  let release; const gate = new Promise(resolve => { release = resolve; });
  const h = harness({ wait: () => gate }); const task = h.context.selectOpenedProjectFile();
  if (change === 'cancel') h.context.cancelProjectReveal();
  if (change === 'tab') h.live.activeTabId = 'other';
  if (change === 'workspace') h.context.workspaceLoadGeneration++;
  if (change === 'listing') h.context.treeListingGeneration++;
  release(); await task; h.context.applyPendingProjectReveal();
  assert.equal(h.expanded.size, 0); assert.equal(h.calls.focus, 0);
});
for (const missing of ['directory', 'file', 'junction']) test(`不存在或禁止展开时不改变选择 ${missing}`, async () => {
  const h = harness();
  if (missing === 'directory') h.listings.docs = [];
  if (missing === 'file') h.listings['docs/deep'] = [];
  if (missing === 'junction') h.listings.docs[0].hasChildren = false;
  await h.context.selectOpenedProjectFile(); h.context.applyPendingProjectReveal();
  assert.equal(h.expanded.size, 0); assert.equal(h.calls.focus, 0);
});
test('挂载前用户已有新意图，不再抢焦点', async () => {
  const h = harness({ mounted: false }); await h.context.selectOpenedProjectFile();
  h.context.cancelProjectReveal(); h.mount(); h.context.applyPendingProjectReveal();
  assert.equal(h.calls.focus, 0);
});
test('Windows分隔符和大小写按实际树路径定位', async () => {
  const h = harness(); h.tab.path = 'DOCS\\deep\\FILE.txt';
  await h.context.selectOpenedProjectFile(); h.context.applyPendingProjectReveal();
  assert.equal(h.calls.focus, 1);
});
