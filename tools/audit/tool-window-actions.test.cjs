// 执行真实布局逻辑，验证标题隐藏不依赖活动归属。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync('web/src/live-data.js', 'utf8');
function harness(side, bottom, activeRail) {
  const layout = { side, bottom, activeRail, userDriven: true };
  const calls = { render: 0, terminal: 0, remember: 0 };
  const context = { currentLayout: () => layout, window: { __augitRenderToolLayout: () => calls.render++ },
    document: { querySelector: () => null }, endPanelDrag() {}, clearDiffBoundaryHint() {},
    rememberTreeStateBeforeRender: () => calls.remember++, rememberCommitFocusBeforeRender() {},
    releaseFileHistoryPreview() {}, rebindAfterRender() {}, bindToolRail() {},
    refresh() {}, ensureTerminal: () => calls.terminal++, RAIL_SIDE: ['project', 'commit'],
    RAIL_BOTTOM_VALUE: { terminal: 'terminal', history: 'git' } };
  vm.createContext(context);
  vm.runInContext(source.slice(source.indexOf('function toolRegionHidden('), source.indexOf('/** 从当前 DOM')), context);
  vm.runInContext(source.slice(source.indexOf('function hideToolRegion('), source.indexOf('function bindToolRail(')), context);
  return { layout, calls, context };
}
for (const side of ['project', 'commit']) for (const bottom of ['git', 'file-history', 'branch-compare', 'terminal']) {
  for (const active of ['', 'project', 'commit', 'history', 'terminal']) for (const region of ['side', 'bottom']) {
    test(`${side}/${bottom}/${active || '正文'} 隐藏 ${region} 并恢复`, () => {
      const h = harness(side, bottom, active);
      h.context.hideToolRegion(region);
      assert.equal(h.context.toolRegionHidden(h.layout, region), true);
      assert.equal(h.context.toolRegionHidden(h.layout, region === 'side' ? 'bottom' : 'side'), false);
      assert.equal(h.layout.side, side); assert.equal(h.layout.bottom, bottom);
      const renders = h.calls.render;
      h.context.hideToolRegion(region); assert.equal(h.calls.render, renders);
      h.context.applyRailAction(region === 'side' ? side : bottom === 'terminal' ? 'terminal' : 'history');
      assert.equal(h.context.toolRegionHidden(h.layout, region), false);
      assert.equal(h.layout.side, side); assert.equal(h.layout.bottom, bottom);
      assert.equal(h.calls.remember, 1);
    });
  }
}
test('拒绝未知区域且双区域可以独立收起恢复', () => {
  const h = harness('project', 'git', '');
  h.context.hideToolRegion('window'); assert.equal(h.calls.render, 0);
  h.context.hideToolRegion('side'); h.context.hideToolRegion('bottom');
  assert.equal(h.layout.sideHidden, true); assert.equal(h.layout.bottomHidden, true);
  h.context.applyRailAction('history'); assert.equal(h.layout.sideHidden, true);
  assert.equal(h.layout.bottomHidden, false);
});
test('所有标题隐藏按钮显式标记；删除占位，保留真实终端菜单与窗口动作', () => {
  const template = fs.readFileSync('web/src/mockup.js', 'utf8');
  assert.equal((template.match(/data-tool-hide=/g) || []).length, 13);
  assert.ok(!template.includes('aria-label="More"'));
  assert.ok(!template.includes('<button class="icon-button">${icon("ellipsis-vertical")}</button>'));
  assert.ok(template.includes('aria-label="More Actions"'));
  assert.ok(template.includes('data-window-action="minimize"'));
  assert.ok(source.includes("hideTool.closest('.side-tool > .tool-header, .bottom-tool > .bottom-header')"));
  assert.equal(template, fs.readFileSync('docs/ux-mockups/mockup.js', 'utf8'));
});
