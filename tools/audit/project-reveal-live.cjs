// 真实外壳与隔离仓库：验证项目定位、分帧挂载、缓存复用和正文保持。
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
  const [modulePath, executable, reportPath, requestedWebRoot] = process.argv.slice(2);
  assert.ok(modulePath && executable && reportPath);
  const { chromium } = require(modulePath);
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'Augit-project-reveal-'));
  const repo = path.join(root, 'repo');
  let webRoot = requestedWebRoot;
  const report = { platform: os.release(), executable: path.resolve(executable), webRoot: webRoot || null,
    note: '真实 WebView2 项目定位：350行目录、折叠祖先、重复点击和正文身份隔离。', samples: [] };
  let child, browser, page, tracked = [];
  try {
    await fs.mkdir(repo);
    await fs.mkdir(path.join(repo, 'docs/deep'), { recursive: true });
    await Promise.all(Array.from({ length: 350 }, (_, i) => fs.writeFile(path.join(repo, 'docs/deep', String(i).padStart(3, '0') + '.txt'), 'fixture')));
    await fs.writeFile(path.join(repo, 'docs/deep/target.txt'), 'REVEAL_CONTENT');
    const git = (...args) => execute('git', ['-C', repo, ...args], { windowsHide: true, timeout: 30000 });
    await git('init', '-b', 'main');
    await fs.writeFile(path.join(repo, 'refresh.txt'), 'INITIAL_CONTENT\n');
    await git('add', 'refresh.txt');
    await git('-c', 'user.name=Augit Audit', '-c', 'user.email=audit@example.invalid', 'commit', '-m', 'test: fixture');
    const web = webRoot || path.join(path.dirname(path.resolve(executable)), 'web');
    report.liveDataSha256 = createHash('sha256').update(await fs.readFile(path.join(web, 'src/live-data.js'))).digest('hex');
    const listener = net.createServer();
    await new Promise(resolve => listener.listen(0, '127.0.0.1', resolve));
    report.port = listener.address().port;
    await new Promise(resolve => listener.close(resolve));
    child = spawn(path.resolve(executable), ['--workspace', repo, '--open', 'docs/deep/target.txt', '--no-session-restore',
      '--settings-file', path.join(root, 'settings.json'), '--user-data-folder', path.join(root, 'profile'),
      '--browser-args', `--remote-debugging-port=${report.port}`, ...(webRoot ? ['--web-root', path.resolve(webRoot)] : [])],
    { windowsHide: !process.env.AUGIT_REVEAL_VISUAL_WAIT_MS, stdio: 'ignore' });
    report.pid = child.pid;
    let spawnError;
    child.on('error', error => { spawnError = error; });
    await waitAsyncCondition(async () => {
      if (spawnError) throw spawnError;
      if (child.exitCode !== null || child.signalCode !== null) throw Error('外壳提前退出 ' + child.exitCode);
      try { return (await (await fetch(`http://127.0.0.1:${report.port}/json/list`, { signal: AbortSignal.timeout(500) })).json())
        .some(target => target.url.includes('/index.html')); } catch { return false; }
    }, { timeout: 45000, label: '外壳 CDP' });
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${report.port}`);
    await waitAsyncCondition(async () => {
      page = browser.contexts().flatMap(context => context.pages()).find(item => item.url().includes('/index.html'));
      return !!page;
    }, { timeout: 15000, label: 'CDP 页面导航' });
    await page.waitForFunction(() => window.__augitReady && window.__augitGitReady && window.__augitHistoryReady && window.__augitRefsReady);
    await page.waitForFunction(() => document.querySelector('.editor-content')?.textContent.includes('REVEAL_CONTENT'));
    await delay(500);
    tracked = await processTree(child.pid);
    const original = await page.evaluate(() => ({ id: window.__augitLive.activeTabId, count: window.__augitLive.tabs.length }));
    await page.evaluate(() => {
      window.__revealCalls = [];
      const post = chrome.webview.postMessage.bind(chrome.webview);
      chrome.webview.postMessage = message => { window.__revealCalls.push(typeof message === 'string' ? JSON.parse(message) : message); post(message); };
      window.__revealEditor = document.querySelector('.editor-content');
    });
    await page.locator('[aria-label="Collapse Project Tree"]').click();
    await page.waitForFunction(() => document.querySelectorAll('.side-content.tree .tree-row').length === 1);
    await page.locator('[aria-label="Select Opened File"]').click();
    await page.waitForFunction(() => {
      const row = document.querySelector('.tree-row[data-tree-path="docs/deep/target.txt"]');
      return row && row.classList.contains('selected') && document.activeElement === row;
    });
    await delay(500);
    report.first = await page.evaluate(() => {
      const row = document.querySelector('.tree-row[data-tree-path="docs/deep/target.txt"]');
      const box = row.getBoundingClientRect(); const host = row.closest('.tree').getBoundingClientRect();
      return { visible: box.top >= host.top && box.bottom <= host.bottom + 1,
        sameEditor: document.querySelector('.editor-content') === window.__revealEditor,
        id: window.__augitLive.activeTabId, count: window.__augitLive.tabs.length,
        selected: row.getAttribute('aria-selected'), reads: window.__revealCalls.filter(m => m.method === 'workspace/list').map(m => m.params.path),
        documentReads: window.__revealCalls.filter(m => m.method === 'document/read').length,
        label: document.querySelector('[aria-label="Select Opened File"]').title };
    });
    assert.equal(report.first.visible, true); assert.equal(report.first.sameEditor, true);
    assert.equal(report.first.id, original.id); assert.equal(report.first.count, original.count);
    assert.equal(report.first.selected, 'true'); assert.equal(report.first.documentReads, 0);
    assert.ok(report.first.reads.every(p => ['', 'docs', 'docs/deep'].includes(p)));
    assert.equal(report.first.label, 'Select Opened File');
    await fs.mkdir(path.dirname(path.resolve(reportPath)), { recursive: true });
    console.log('定位完成，测试实例PID：' + child.pid);
    await delay(Number(process.env.AUGIT_REVEAL_VISUAL_WAIT_MS || 0));
    await page.evaluate(() => { window.__revealCalls = []; });
    await page.locator('[aria-label="Collapse Project Tree"]').click();
    await page.waitForFunction(() => document.querySelectorAll('.side-content.tree .tree-row').length === 1);
    await page.locator('[aria-label="Select Opened File"]').click();
    await page.waitForFunction(() => document.activeElement?.dataset.treePath === 'docs/deep/target.txt');
    report.repeatReads = await page.evaluate(() => window.__revealCalls.filter(m => m.method === 'workspace/list').length);
    assert.equal(report.repeatReads, 0);
    report.errors = await page.evaluate(() => window.__augitErrors || []);
    assert.deepEqual(report.errors, []);
    await page.evaluate(() => { void import('./src/bridge.js').then(m => m.invoke('window/close')); });
    await waitAsyncCondition(async () => child.exitCode !== null || child.signalCode !== null, { timeout: 15000 });
    report.exitCode = child.exitCode; assert.equal(child.exitCode, 0);
  } catch (error) {
    report.error = String(error.stack || error);
    console.error(report.error);
    report.state = await page?.evaluate(() => ({ errors: window.__augitErrors, error: window.__augitError,
      text: document.querySelector('.editor-content')?.textContent.slice(0, 1000), ready: window.__augitReady,
      git: window.__augitGitReady, history: window.__augitHistoryReady, refs: window.__augitRefsReady })).catch(() => null);
    throw error;
  } finally {
    if (child?.pid && child.exitCode === null && child.signalCode === null) {
      tracked = await processTree(child.pid);
      await page?.evaluate(() => { void import('./src/bridge.js').then(m => m.invoke('window/close')); }).catch(() => {});
      try { await waitAsyncCondition(async () => child.exitCode !== null || child.signalCode !== null, { timeout: 10000 }); }
      catch { report.forced = true; child.kill(); await waitAsyncCondition(async () => child.exitCode !== null || child.signalCode !== null, { timeout: 5000 }); }
    }
    await browser?.close().catch(() => {});
    await delay(500);
    report.survivors = await survivingProcesses(tracked);
    assert.equal(path.dirname(root), path.resolve(os.tmpdir()));
    assert.ok(path.basename(root).startsWith('Augit-project-reveal-'));
    await fs.rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    report.temporaryRemoved = true;
    await fs.mkdir(path.dirname(path.resolve(reportPath)), { recursive: true });
    await fs.writeFile(reportPath, JSON.stringify(report, null, 2) + '\n');
    console.log(JSON.stringify(report));
    assert.deepEqual(report.survivors, []);
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
