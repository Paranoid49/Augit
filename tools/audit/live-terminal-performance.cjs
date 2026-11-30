// 验证真实 xterm 的懒加载、关闭竞态、失败重试及原有键盘/输出行为。
const assert = require('node:assert/strict');
const { waitAsyncCondition } = require('./wait-async-condition.cjs');

function instrument() {
  let constructor;
  window.__perfTerms = [];
  Object.defineProperty(window, 'Terminal', {
    configurable: true,
    get() { return constructor; },
    set(original) {
      constructor = class extends original {
        constructor(options) { super(options); window.__perfTerms.push(this); }
      };
    },
  });
  window.__terminalBootOutput = 'READY_FROM_SHELL\r\n';
}

module.exports = async ({ openScene, check }) => {
  await require('./live-terminal.cjs')({ openScene, check });
  const { page, errors } = await openScene('scene=text-viewer&theme=light', instrument);
  const toggle = page.locator('.tool-rail [data-tool="terminal"]');
  let release;
  try {
    assert.equal(await page.evaluate(() => typeof window.Terminal), 'undefined');
    assert.equal(await page.evaluate(() => performance.getEntriesByType('resource').filter(r => /\/vendor\/xterm\//.test(r.name)).length), 0);
    check('未打开终端时不加载 xterm 脚本或样式', true);
    const gate = new Promise(resolve => { release = resolve; });
    let requested = false;
    await page.route('**/vendor/xterm/xterm.js', async route => { requested = true; await gate; await route.continue(); });
    await toggle.click();
    await waitAsyncCondition(async () => requested);
    assert.match(await page.locator('.terminal-session').innerText(), /Starting/);
    await page.locator('.terminal-session-close').click();
    await page.waitForFunction(() => !document.querySelector('.terminal-session'));
    release();
    await page.waitForFunction(() => typeof window.FitAddon?.FitAddon === 'function');
    assert.equal(await page.evaluate(() => (window.__terminalCalls || []).includes('terminal/start')), false);
    assert.equal(await page.evaluate(() => window.__perfTerms.length), 0);
    check('加载中关闭标签后，旧请求不创建终端控件或 Shell', true);

    await toggle.click();
    await page.waitForFunction(() => window.__augitTerminalReady);
    await page.waitForFunction(() => window.__perfTerms[0]?.buffer.active.getLine(0)?.translateToString().includes('READY_FROM_SHELL'));
    const editor = await page.locator('.editor-content').elementHandle();
    await page.locator('.xterm-helper-textarea').press('Tab');
    await page.waitForFunction(() => window.__terminalWrites?.includes('\t'));
    await page.locator('.xterm-helper-textarea').press('Escape');
    assert.equal(await page.evaluate(() => document.activeElement.closest('.editor-content') !== null), true);
    assert.equal(await page.evaluate(() => window.__terminalWrites?.includes('\u001b')), false);
    check('重新打开可显示初始输出，Tab 进入 Shell，Esc 返回正文', true);
    const reads = () => page.evaluate(() => (window.__terminalCalls || []).filter(m => m === 'terminal/read').length);
    let before = await reads();
    await page.waitForTimeout(1200);
    assert.ok(await reads() - before < 9, '可见空闲终端应减少空查询');

    await page.locator('.terminal-tool [aria-label="Hide Terminal"]').click();
    await page.waitForFunction(() => !document.querySelector('.terminal-tool'));
    await page.waitForTimeout(1200);
    before = await reads();
    await page.waitForTimeout(2000);
    assert.ok(await reads() - before <= 3, '隐藏空闲终端应进一步减少空查询');
    await page.evaluate(() => { window.__terminalSession.buffer += 'HIDDEN_OUTPUT\r\n'; });
    await toggle.click();
    await page.waitForSelector('.terminal-session-close');
    await page.waitForFunction(() => {
      const b = window.__perfTerms[0].buffer.active;
      return Array.from({ length: b.length }, (_, i) => b.getLine(i)?.translateToString()).join('\n').includes('HIDDEN_OUTPUT');
    });
    assert.equal(await editor.evaluate(node => node === document.querySelector('.editor-content')), true);
    assert.equal(await page.evaluate(() => window.__perfTerms.length), 1);
    await page.locator('.terminal-session-close').click();
    await page.waitForFunction(() => !window.__terminalSession);
    check('隐藏和恢复保留输出、Shell 及正文，关闭释放会话', true);
    const stoppedReads = await reads();
    await page.waitForTimeout(300);
    assert.equal(await reads(), stoppedReads, '关闭后不再轮询');
    check('可见/隐藏空闲时降低查询频率，关闭后停止查询', true);
    assert.deepEqual(errors, []);
  } catch (error) {
    console.error(await page.evaluate(() => ({ layout: window.__augitLive.layout,
      tabs: window.__augitLive.terminalTabs, bottom: document.querySelector('.bottom-tool')?.outerHTML.slice(0, 2500) })));
    throw error;
  } finally { release?.(); await page.close(); }

  const retry = await openScene('scene=text-viewer&theme=light', instrument);
  try {
    await retry.page.route('**/vendor/xterm/xterm.js', route => route.abort());
    await retry.page.locator('.tool-rail [data-tool="terminal"]').click();
    await retry.page.waitForFunction(() => document.querySelector('.toast')?.textContent.includes('Cannot load terminal resources'));
    assert.equal(await retry.page.evaluate(() => (window.__terminalCalls || []).includes('terminal/start')), false);
    await retry.page.unroute('**/vendor/xterm/xterm.js');
    await retry.page.locator('.terminal-session-close').click();
    await retry.page.waitForFunction(() => !document.querySelector('.terminal-session'));
    await retry.page.locator('.tool-rail [data-tool="terminal"]').click();
    await retry.page.waitForFunction(() => window.__augitTerminalReady === true);
    check('资源加载失败显示原因，重新打开可恢复，不留下坏控件', true);
    await retry.page.locator('.terminal-session-close').click();
    await retry.page.waitForFunction(() => !window.__terminalSession);
    assert.deepEqual(retry.errors, []);
  } finally { await retry.page.close(); }

  const delayed = await openScene('scene=text-viewer&theme=light', instrument);
  let releaseDelayed;
  try {
    const gate = new Promise(resolve => { releaseDelayed = resolve; });
    let requested = false;
    await delayed.page.route('**/vendor/xterm/xterm.js', async route => { requested = true; await gate; await route.continue(); });
    await delayed.page.locator('.tool-rail [data-tool="terminal"]').click();
    await waitAsyncCondition(async () => requested);
    await delayed.page.locator('.editor-content .code-view').focus();
    releaseDelayed();
    await delayed.page.waitForFunction(() => window.__augitTerminalReady === true);
    assert.equal(await delayed.page.evaluate(() => !!document.activeElement.closest('.editor-content')), true);
    check('资源加载期间转向正文后，终端就绪不抢回焦点', true);
    await delayed.page.locator('.terminal-session-close').click();
    await delayed.page.waitForFunction(() => !window.__terminalSession);
    assert.deepEqual(delayed.errors, []);
  } finally { releaseDelayed?.(); await delayed.page.close(); }
};
