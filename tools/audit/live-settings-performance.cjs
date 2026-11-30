// 验证独立设置入口只加载共享设置实现，保留分类、搜索、草稿和保存语义。
const assert = require('node:assert/strict');
module.exports = async ({ openScene, check }) => {
  await require('./live-settings-state.cjs')({ openScene, check });
  for (const theme of ['light', 'dark']) {
    const scene = await openScene(`surface=settings&theme=${theme}`, () => {
      const original = window.__hostStub;
      window.__settingsMethods = [];
      window.__hostStub = async (method, params) => {
        window.__settingsMethods.push(method);
        if (method === 'window/settings-ready') return { saving: false, page: 'appearance' };
        return original(method, params);
      };
    });
    const { page } = scene;
    try {
      const assets = await page.evaluate(() => performance.getEntriesByType('resource').map(r => r.name));
      assert.ok(assets.some(name => name.includes('settings-controller.js')));
      assert.ok(assets.every(name => !/\/(live-data|mockup|large-text-view|current-find|terminal-loader)\.js/.test(name)));
      assert.equal(await page.locator('.settings-dialog').count(), 1);
      assert.equal(await page.locator('[data-fixed-ui-font]').textContent(), 'Microsoft YaHei UI');
      check(`${theme} 独立设置未加载主工作区代码`, true);
      await page.locator('[data-setting="fontSize"]').fill('17');
      await page.locator('[data-settings-page="terminal"]').click();
      await page.locator('[data-setting="terminalShell"]').selectOption('Custom');
      await page.locator('[data-setting="terminalCustomCommand"]').fill('cmd.exe');
      await page.locator('[data-settings-nav="back"]').click();
      assert.equal(await page.locator('[data-setting="fontSize"]').inputValue(), '17');
      await page.locator('[data-settings-action="apply"]').click();
      await page.waitForFunction(() => window.__augitLive.settings.fontSize === 17 && window.__augitLive.settings.terminalCustomCommand === 'cmd.exe');
      await page.waitForFunction(() => document.querySelector('.settings-dialog')?.getAttribute('aria-busy') === 'false');
      assert.ok(await page.locator('[data-settings-action="apply"]').isDisabled());
      check(`${theme} 独立设置跨分类草稿与 Apply 保存`, true);
      await page.keyboard.press('Control+f');
      await page.keyboard.type('Monospaced');
      await page.waitForSelector('[data-fixed-code-font]', { timeout: 3000 }).catch(async error => {
        throw new Error(error.message + JSON.stringify(await page.evaluate(() => ({ page: window.__augitLive.settingsPage, filter: window.__augitLive.settingsFilter, input: document.querySelector('[data-settings-filter]').value, active: document.activeElement.tagName, errors: window.__augitErrors }))) + JSON.stringify(scene.errors));
      });
      assert.equal(await page.locator('[data-fixed-code-size]').textContent(), '13');
      await page.keyboard.press('Escape');
      assert.equal(await page.locator('[data-settings-filter]').inputValue(), '');
      const closed = await page.evaluate(() => window.__settingsMethods.filter(x => x === 'window/settings-close').length);
      assert.equal(closed, 0);
      await page.keyboard.press('Escape');
      await page.waitForFunction(() => window.__settingsMethods.includes('window/settings-close'));
      assert.deepEqual(scene.errors, []);
      assert.ok(await page.evaluate(() => window.__settingsMethods.every(x => !/^(workspace\/|terminal\/|document\/|git\/(status|history|references))/.test(x))));
      check(`${theme} 独立设置搜索、Esc 与宿主调用范围`, true);
    } finally { await page.close(); }
  }
};
