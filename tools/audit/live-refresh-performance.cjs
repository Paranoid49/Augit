// 用真实网页与受控宿主验证：慢 Git 响应不能阻塞连续正文更新。
const assert = require('node:assert/strict');
const { waitAsyncCondition } = require('./wait-async-condition.cjs');

function instrument() {
  const original = window.__hostStub;
  window.__refreshProbe = { hold: false, pending: [], calls: {}, text: null, diff: null };
  window.__releaseRefresh = () => {
    window.__refreshProbe.hold = false;
    window.__refreshProbe.pending.splice(0).forEach(resolve => resolve());
  };
  window.__hostStub = async (method, params) => {
    const probe = window.__refreshProbe;
    probe.calls[method] = (probe.calls[method] || 0) + 1;
    if (probe.hold && ['git/status', 'git/history', 'git/references', 'git/remotes', 'git/stashes', 'git/worktrees'].includes(method)) {
      await new Promise(resolve => probe.pending.push(resolve));
    }
    const result = await original(method, params);
    if (method === 'document/read' && probe.text !== null && params.path === 'docs/notes.txt') return { ...result, text: probe.text };
    if (method === 'git/diff' && probe.diff !== null) {
      return { ...result, rows: result.rows.map(row => ({ ...row, oldText: probe.diff, newText: probe.diff, oldChanges: [], newChanges: [] })) };
    }
    return result;
  };
}

module.exports = async ({ openScene, check }) => {
  await require('./live-workspace-delivery.cjs')({ openScene, check });
  const scene = await openScene('scene=text-viewer&theme=light', instrument);
  const page = scene.page;
  try {
    await page.waitForFunction(() => window.__augitRefsReady === true);
    await page.keyboard.press('Escape');
    const identity = await page.locator('.editor-content .code-view').elementHandle();
    await page.evaluate(() => {
      window.__refreshProbe.hold = true;
      window.__refreshProbe.text = 'FIRST_REFRESH\nsecond line\n';
      window.__hostPush('workspace-changed', { files: ['D:/live-ws/docs/notes.txt'], gitMetadata: true });
    });
    await page.waitForFunction(() => document.querySelector('.editor-content')?.textContent.includes('FIRST_REFRESH'), null, { timeout: 3000 });
    assert.ok(await page.evaluate(() => window.__refreshProbe.pending.length >= 2));
    check('Git 响应未返回时当前正文已经显示新内容', true);
    assert.equal(await identity.evaluate(node => node === document.querySelector('.editor-content .code-view')), true);
    check('外部正文更新复用查看器节点', true);
    const counts = await page.evaluate(() => ({ ...window.__refreshProbe.calls }));
    for (const text of ['SECOND_REFRESH\n', 'THIRD_REFRESH\n']) {
      await page.evaluate(text => {
        window.__refreshProbe.text = text;
        window.__hostPush('workspace-changed', { files: ['D:/live-ws/docs/notes.txt'], gitMetadata: true });
      }, text);
      await page.waitForFunction(text => document.querySelector('.editor-content')?.textContent.includes(text.trim()), text, { timeout: 3000 });
    }
    assert.equal(await page.evaluate(() => window.__refreshProbe.calls['git/status']), counts['git/status']);
    check('慢 Git 期间连续两个文件批次仍更新，状态查询不堆积', true);
    await page.evaluate(() => window.__releaseRefresh());
    await waitAsyncCondition(async () => page.evaluate(count => window.__refreshProbe.calls['git/status'] === count + 1, counts['git/status']));
    check('Git 查询完成后合并补读一次最新状态', true);
    await page.evaluate(() => { window.__refreshProbe.text = null; window.__deletedPaths = ['docs/notes.txt']; window.__missingDocs = ['docs/notes.txt'];
      window.__hostPush('workspace-changed', { files: ['D:/live-ws/docs/notes.txt'], gitMetadata: false }); });
    await page.waitForFunction(() => !window.__augitLive.tabs.some(tab => tab.path === 'docs/notes.txt'));
    check('当前文件缺失时仍按最新 Git 删除状态关闭标签', true);
    assert.deepEqual(scene.errors, []);
  } finally { await page.evaluate(() => window.__releaseRefresh()).catch(() => {}); await page.close(); }

  const diffScene = await openScene('scene=commit-diff&theme=dark', instrument);
  const diffPage = diffScene.page;
  try {
    await diffPage.waitForFunction(() => window.__augitRefsReady === true);
    await diffPage.locator('.changes-list .change-file-row').first().dblclick();
    await diffPage.waitForFunction(() => !!window.__augitLive.diff);
    const initial = await diffPage.evaluate(() => {
      window.__refreshProbe.hold = true;
      window.__refreshProbe.diff = 'REFRESH_DIFF_SENTINEL';
      window.__hostPush('workspace-changed', { files: ['D:/live-ws/' + window.__augitLive.diff.path], gitMetadata: true });
      return { active: window.__augitLive.activeTabId, mode: window.__augitLive.diffMode };
    });
    await diffPage.waitForFunction(() => document.querySelector('.editor-content')?.textContent.includes('REFRESH_DIFF_SENTINEL'), null, { timeout: 3000 });
    assert.ok(await diffPage.evaluate(() => window.__refreshProbe.pending.length > 0));
    assert.deepEqual(await diffPage.evaluate(() => ({ active: window.__augitLive.activeTabId, mode: window.__augitLive.diffMode })), initial);
    check('慢 Git 查询期间 Diff 已更新并保持比较标签和显示模式', true);
    const before = await diffPage.evaluate(() => window.__refreshProbe.calls['git/diff']);
    await diffPage.evaluate(() => window.__hostPush('workspace-changed', { files: ['D:/live-ws/other.txt'], gitMetadata: false }));
    await diffPage.waitForTimeout(200);
    assert.equal(await diffPage.evaluate(() => window.__refreshProbe.calls['git/diff']), before);
    check('无关文件变化不重新请求当前 Diff', true);
    assert.deepEqual(diffScene.errors, []);
  } finally { await diffPage.evaluate(() => window.__releaseRefresh()).catch(() => {}); await diffPage.close(); }
};
