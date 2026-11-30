// 独立配置与进程句柄；记录真实外壳的冷开、预热重开及设置功能，不将 CDP 就绪当屏幕首帧。
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const net = require('node:net');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { spawn, execFile } = require('node:child_process');
const execute = require('node:util').promisify(execFile);
const { processTree, survivingProcesses } = require('./measure-on-demand.cjs');
const { waitAsyncCondition } = require('./wait-async-condition.cjs');
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
async function main() {
  const [modulePath, executable, output, requestedWeb, baselineRef] = process.argv.slice(2);
  assert.ok(modulePath && executable && output && requestedWeb);
  const { chromium } = require(modulePath);
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'Augit-settings-demand-'));
  const report = { executable: path.resolve(executable), baselineRef, root, platform: os.release(), opens: [],
    limitation: 'CDP 与原生状态计时，不是桌面像素首帧；工作集含共享页。' };
  let child, browser, page, tracked = [];
  const ended = () => child.exitCode !== null || child.signalCode !== null;
  try {
    let web = path.resolve(requestedWeb);
    if (baselineRef) {
      web = path.join(root, 'web');
      await fs.cp(requestedWeb, web, { recursive: true });
      for (const file of ['index.html', 'settings-surface.html', 'src/live-data.js', 'src/mockup.js']) {
        const data = await execute('git', ['show', `${baselineRef}:web/${file}`], { encoding: 'buffer', maxBuffer: 4 * 1024 * 1024, windowsHide: true });
        await fs.writeFile(path.join(web, file), data.stdout);
      }
    }
    report.hashes = {};
    for (const file of ['index.html', 'settings-surface.html', 'src/live-data.js', 'src/mockup.js', 'src/settings-controller.js', 'src/settings-surface.js', 'src/ui-foundation.js', 'src/settings-view.js']) {
      report.hashes[file] = createHash('sha256').update(await fs.readFile(path.join(web, file))).digest('hex');
    }
    report.hashes.executable = createHash('sha256').update(await fs.readFile(executable)).digest('hex');
    const repo = path.join(root, 'repo'); await fs.mkdir(repo);
    await execute('git', ['-C', repo, 'init', '-b', 'main'], { windowsHide: true });
    await fs.writeFile(path.join(repo, 'view.txt'), 'Settings measurement\n');
    const listener = net.createServer();
    await new Promise(resolve => listener.listen(0, '127.0.0.1', resolve));
    report.port = listener.address().port; await new Promise(resolve => listener.close(resolve));
    const started = performance.now();
    child = spawn(path.resolve(executable), ['--workspace', repo, '--open', 'view.txt', '--no-session-restore',
      '--web-root', web, '--settings-file', path.join(root, 'settings.json'), '--user-data-folder', path.join(root, 'profile'),
      '--browser-args', `--remote-debugging-port=${report.port}`], { windowsHide: true, stdio: 'ignore' });
    report.pid = child.pid;
    let spawnError; child.on('error', error => { spawnError = error; });
    await waitAsyncCondition(async () => {
      if (spawnError) throw spawnError;
      if (ended()) throw Error('外壳提前退出');
      try { return (await (await fetch(`http://127.0.0.1:${report.port}/json/list`, { signal: AbortSignal.timeout(500) })).json()).some(t => t.url.includes('/index.html')); }
      catch { return false; }
    }, { timeout: 45000, label: '外壳 CDP' });
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${report.port}`);
    await waitAsyncCondition(async () => { page = browser.contexts().flatMap(c => c.pages()).find(p => p.url().includes('/index.html')); return !!page; });
    await page.waitForFunction(() => window.__augitReady === true);
    report.mainReadyMs = performance.now() - started;
    const invoke = (method, params = {}) => page.evaluate(async ({ method, params }) => (await import('/src/bridge.js')).invoke(method, params), { method, params });
    await page.evaluate(() => {
      const post = chrome.webview.postMessage.bind(chrome.webview);
      chrome.webview.postMessage = raw => {
        const request = typeof raw === 'string' ? JSON.parse(raw) : raw;
        if (request.method === 'window/settings-open') window.__settingsRequestAt = performance.now();
        post(raw);
      };
    });
    for (let iteration = 0; iteration < 3; iteration++) {
      if (iteration) await delay(2500);
      const before = await invoke('window/settings-state');
      const at = performance.now();
      await page.locator('.titlebar [aria-label="Settings"]').click();
      let native;
      await waitAsyncCondition(async () => { native = await invoke('window/settings-state'); return native.ready === true; }, { timeout: 20000, label: '设置原生就绪' });
      const nativeReadyMs = performance.now() - at;
      const requestToReadyMs = await page.evaluate(() => performance.now() - window.__settingsRequestAt);
      let settings;
      await waitAsyncCondition(async () => { settings = browser.contexts().flatMap(c => c.pages()).find(p => p.url().includes('surface=settings')); return !!settings; });
      await settings.waitForFunction(() => window.__augitReady && window.__augitSettingsReady);
      try { await settings.waitForFunction(() => document.activeElement === document.querySelector('[data-settings-filter]'), null, { timeout: 2000 }); }
      catch { report.focusDiagnostic = await settings.evaluate(() => ({ active: document.activeElement?.outerHTML, filters: [...document.querySelectorAll('[data-settings-filter]')].map(e => e.outerHTML), ready: window.__augitReady, settingsReady: window.__augitSettingsReady })); }
      const details = await settings.evaluate(() => ({ errors: window.__augitErrors || [], error: window.__augitError,
        focused: document.activeElement === document.querySelector('[data-settings-filter]'),
        resources: performance.getEntriesByType('resource').map(r => ({ name: new URL(r.name).pathname, bytes: r.decodedBodySize, duration: r.duration })),
        navigation: performance.getEntriesByType('navigation').map(n => ({ interactive: n.domInteractive, loaded: n.loadEventEnd })),
        nodes: document.querySelectorAll('*').length }));
      assert.deepEqual(details.errors, []); assert.ok(!details.error, details.error);
      for (const resource of details.resources) resource.fileBytes = (await fs.stat(path.join(web, resource.name))).size;
      report.opens.push({ requestToReadyMs, iteration, preexisting: before.active, nativeReadyMs, observedReadyMs: performance.now() - at, native, ...details });
      for (const category of ['file-view', 'git', 'terminal', 'appearance']) await settings.locator(`[data-settings-page="${category}"]`).click();
      await settings.locator('[data-setting="fontSize"]').fill(String(14 + iteration));
      await settings.locator('[data-settings-action="apply"]').click();
      await settings.waitForFunction(size => window.__augitLive.settings.fontSize === size && document.querySelector('.settings-dialog').getAttribute('aria-busy') === 'false', 14 + iteration);
      assert.equal((await invoke('settings/read')).fontSize, 14 + iteration);
      const theme = await page.evaluate(() => document.body.dataset.theme || 'light');
      await settings.locator('[data-setting="theme"]').selectOption(theme === 'dark' ? 'Light' : 'Dark');
      await page.waitForFunction(original => (document.body.dataset.theme || 'light') !== original, theme);
      const closeAt = performance.now();
      await settings.locator('[data-settings-action="cancel"]').click();
      await waitAsyncCondition(async () => (await invoke('window/settings-state')).active === false);
      await page.waitForFunction(original => (document.body.dataset.theme || 'light') === original, theme);
      report.opens.at(-1).closeMs = performance.now() - closeAt;
    }
    tracked = await processTree(child.pid); report.processes = tracked;
    await page.evaluate(() => { void import('/src/bridge.js').then(m => m.invoke('window/close')); });
    await waitAsyncCondition(async () => ended(), { timeout: 15000 });
    report.exitCode = child.exitCode; assert.equal(child.exitCode, 0);
  } catch (error) { report.error = String(error.stack || error); throw error; }
  finally {
    if (child?.pid && !ended()) {
      tracked = await processTree(child.pid);
      await page?.evaluate(() => { void import('/src/bridge.js').then(m => m.invoke('window/close')); }).catch(() => {});
      try { await waitAsyncCondition(async () => ended(), { timeout: 10000 }); }
      catch { report.forced = true; child.kill(); await waitAsyncCondition(async () => ended(), { timeout: 5000 }); }
    }
    await browser?.close().catch(() => {}); await delay(600);
    report.survivors = await survivingProcesses(tracked);
    assert.equal(path.dirname(root), path.resolve(os.tmpdir())); assert.ok(path.basename(root).startsWith('Augit-settings-demand-'));
    await fs.rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }); report.temporaryRemoved = true;
    await fs.mkdir(path.dirname(path.resolve(output)), { recursive: true });
    await fs.writeFile(output, JSON.stringify(report, null, 2) + '\n');
    console.log(JSON.stringify({ output, pid: report.pid, port: report.port, mainReadyMs: report.mainReadyMs,
      opens: report.opens.map(x => ({ ms: x.nativeReadyMs, requestToReadyMs: x.requestToReadyMs, preexisting: x.preexisting, jsBytes: x.resources.filter(r => r.name.endsWith('.js')).reduce((sum, r) => sum + r.fileBytes, 0) })),
      error: report.error, survivors: report.survivors, temporaryRemoved: report.temporaryRemoved }));
    assert.deepEqual(report.survivors, []);
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
