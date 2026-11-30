// 真实外壳与独立仓库：分别测量自然刷新及受控慢 Git 查询下的正文更新时间。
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
  const [modulePath, executable, reportPath, requestedWebRoot, baselineRef] = process.argv.slice(2);
  assert.ok(modulePath && executable && reportPath);
  const { chromium } = require(modulePath);
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'Augit-refresh-perf-'));
  const repo = path.join(root, 'repo');
  let webRoot = requestedWebRoot;
  const report = { platform: os.release(), executable: path.resolve(executable), webRoot: webRoot || null,
    note: '真实文件监视器与 WebView2；慢查询通过延迟发送 Git 只读请求模拟。DOM 文字可见不等同屏幕首帧。', samples: [] };
  let child, browser, page, tracked = [];
  try {
    if (baselineRef) {
      assert.ok(requestedWebRoot, '基线需要当前 web 目录');
      webRoot = path.join(root, 'web');
      await fs.cp(requestedWebRoot, webRoot, { recursive: true });
      const baseline = await execute('git', ['show', `${baselineRef}:web/src/live-data.js`], { maxBuffer: 4 * 1024 * 1024 });
      await fs.writeFile(path.join(webRoot, 'src/live-data.js'), baseline.stdout);
      report.baselineRef = baselineRef;
    }
    await fs.mkdir(repo);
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
    child = spawn(path.resolve(executable), ['--workspace', repo, '--open', 'refresh.txt', '--no-session-restore',
      '--settings-file', path.join(root, 'settings.json'), '--user-data-folder', path.join(root, 'profile'),
      '--browser-args', `--remote-debugging-port=${report.port}`, ...(webRoot ? ['--web-root', path.resolve(webRoot)] : [])],
    { windowsHide: true, stdio: 'ignore' });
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
    await page.waitForFunction(() => document.querySelector('.editor-content')?.textContent.includes('INITIAL_CONTENT'));
    await delay(1000);
    tracked = await processTree(child.pid);
    await page.evaluate(() => {
      const post = chrome.webview.postMessage.bind(chrome.webview);
      const pending = new Map();
      window.__refreshDelay = 0;
      window.__delayedGitCount = 0;
      window.__flushDelayedGit = () => {
        window.__refreshDelay = 0;
        for (const [timer, raw] of pending) { clearTimeout(timer); post(raw); }
        pending.clear();
      };
      chrome.webview.postMessage = raw => {
        const request = typeof raw === 'string' ? JSON.parse(raw) : raw;
        if (window.__refreshDelay && ['git/status', 'git/history', 'git/remotes', 'git/references', 'git/stashes', 'git/worktrees'].includes(request.method)) {
          window.__delayedGitCount++;
          const timer = setTimeout(() => { pending.delete(timer); post(raw); }, window.__refreshDelay);
          pending.set(timer, raw);
        } else post(raw);
      };
    });
    for (const slow of [false, true]) {
      for (let i = 0; i < 3; i++) {
        await page.evaluate(slow => { window.__refreshDelay = slow ? 1500 : 0; }, slow);
        const text = `REFRESH_${slow ? 'SLOW' : 'NATURAL'}_${i}`;
        const count = await page.evaluate(() => window.__delayedGitCount);
        const started = performance.now();
        await fs.writeFile(path.join(repo, 'refresh.txt'), text + '\n');
        await page.waitForFunction(text => document.querySelector('.editor-content')?.textContent.includes(text), text,
          { timeout: 10000, polling: 10 });
        const sample = { slowGit: slow, iteration: i, contentMs: performance.now() - started,
          delayedQueries: await page.evaluate(() => window.__delayedGitCount) - count };
        report.samples.push(sample);
        // 放行全部审计延迟后再开始下一轮，避免上一轮占用混进自然刷新。
        await page.evaluate(() => window.__flushDelayedGit());
        await delay(800);
      }
    }
    report.errors = await page.evaluate(() => window.__augitErrors || []);
    assert.deepEqual(report.errors, []);
    const closeStart = performance.now();
    await page.evaluate(() => { void import('./src/bridge.js').then(m => m.invoke('window/close')); });
    await waitAsyncCondition(async () => child.exitCode !== null || child.signalCode !== null, { timeout: 15000 });
    report.closeMs = performance.now() - closeStart;
    report.exitCode = child.exitCode;
    assert.equal(child.exitCode, 0);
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
      await page?.evaluate(() => { window.__flushDelayedGit?.(); void import('./src/bridge.js').then(m => m.invoke('window/close')); }).catch(() => {});
      try { await waitAsyncCondition(async () => child.exitCode !== null || child.signalCode !== null, { timeout: 10000 }); }
      catch { report.forced = true; child.kill(); await waitAsyncCondition(async () => child.exitCode !== null || child.signalCode !== null, { timeout: 5000 }); }
    }
    await browser?.close().catch(() => {});
    await delay(500);
    report.survivors = await survivingProcesses(tracked);
    assert.equal(path.dirname(root), path.resolve(os.tmpdir()));
    assert.ok(path.basename(root).startsWith('Augit-refresh-perf-'));
    await fs.rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    report.temporaryRemoved = true;
    await fs.mkdir(path.dirname(path.resolve(reportPath)), { recursive: true });
    await fs.writeFile(reportPath, JSON.stringify(report, null, 2) + '\n');
    console.log(JSON.stringify(report));
    assert.deepEqual(report.survivors, []);
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
