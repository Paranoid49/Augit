// 独立仓库中的真实文件；同一外壳对照基线和候选，结束后释放本次实例和 profile。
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
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'Augit-wrap-demand-'));
  const report = { executable: path.resolve(executable), baselineRef, root, platform: os.release(), samples: [],
    limitation: '真实文件及WebView2；完成时间为DOM加双动画帧，不等同桌面像素。' };
  let child, browser, page, tracked = [];
  const ended = () => child.exitCode !== null || child.signalCode !== null;
  try {
    let web = path.resolve(requestedWeb);
    if (baselineRef) {
      web = path.join(root, 'web'); await fs.cp(requestedWeb, web, { recursive: true });
      for (const file of ['src/live-data.js', 'src/mockup.js', 'src/mockup.css', 'src/large-text-view.js']) {
        const data = await execute('git', ['show', `${baselineRef}:web/${file}`], { encoding: 'buffer', maxBuffer: 4000000, windowsHide: true });
        await fs.writeFile(path.join(web, file), data.stdout);
      }
    }
    report.hashes = {};
    for (const file of ['src/live-data.js', 'src/mockup.js', 'src/mockup.css', 'src/large-text-view.js']) {
      report.hashes[file] = createHash('sha256').update(await fs.readFile(path.join(web, file))).digest('hex');
    }
    const repo = path.join(root, 'repo'); await fs.mkdir(repo);
    await execute('git', ['-C', repo, 'init', '-b', 'main'], { windowsHide: true });
    const text = Array.from({ length: 80000 }, (_, i) => `line ${i + 1} 中文 test ${'abcdefgh '.repeat(12)}`).join('\n');
    await fs.writeFile(path.join(repo, 'large.txt'), text);
    report.fileBytes = Buffer.byteLength(text);
    const listener = net.createServer(); await new Promise(resolve => listener.listen(0, '127.0.0.1', resolve));
    report.port = listener.address().port; await new Promise(resolve => listener.close(resolve));
    child = spawn(path.resolve(executable), ['--workspace', repo, '--open', 'large.txt', '--no-session-restore',
      '--web-root', web, '--settings-file', path.join(root, 'settings.json'), '--user-data-folder', path.join(root, 'profile'),
      '--browser-args', `--remote-debugging-port=${report.port}`], { windowsHide: true, stdio: 'ignore' });
    report.pid = child.pid;
    let spawnError; child.on('error', error => { spawnError = error; });
    await waitAsyncCondition(async () => {
      if (spawnError) throw spawnError;
      if (ended()) throw Error('外壳提前退出');
      try { return (await (await fetch(`http://127.0.0.1:${report.port}/json/list`, { signal: AbortSignal.timeout(500) })).json()).some(t => t.url.includes('/index.html')); }
      catch { return false; }
    }, { timeout: 45000 });
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${report.port}`);
    await waitAsyncCondition(async () => { page = browser.contexts().flatMap(c => c.pages()).find(p => p.url().includes('/index.html')); return !!page; });
    await page.waitForFunction(() => window.__augitReady && document.querySelector('.code-view')?.__augitVirtual?.lineCount === 80000);
    for (let iteration = 0; iteration < 3; iteration++) {
      const sample = await page.evaluate(async () => {
        const started = performance.now();
        document.querySelector('[aria-label="Soft Wraps"]').click();
        const code = document.querySelector('.code-view');
        void code.getBoundingClientRect();
        const synchronousMs = performance.now() - started;
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        return { ms: performance.now() - started, synchronousMs, rows: code.querySelectorAll('.code-line').length, wrap: code.classList.contains('wrap'), virtual: !!code.__augitVirtual, visibility: document.visibilityState, focused: document.hasFocus() };
      });
      report.samples.push(sample); assert.ok(sample.wrap);
      if (!baselineRef) {
        assert.ok(sample.virtual && sample.rows < 120);
        const check = await page.evaluate(async () => {
          const code = document.querySelector('.code-view'), controller = code.__augitVirtual;
          controller.revealLine(79999); await new Promise(resolve => requestAnimationFrame(resolve));
          const row = controller.rowForLine(79999), rect = row.getBoundingClientRect(), box = code.getBoundingClientRect();
          controller.setSelection(0, controller.text.length);
          const transfer = new DataTransfer(); code.dispatchEvent(new ClipboardEvent('copy', { clipboardData: transfer, bubbles: true, cancelable: true }));
          return { text: row.textContent, visible: rect.top >= box.top && rect.top < box.bottom, copy: transfer.getData('text/plain') === controller.text };
        });
        assert.ok(check.visible && check.copy && check.text.includes('line 79999')); report.behavior = check;
      }
      await page.evaluate(() => document.querySelector('[aria-label="Soft Wraps"]').click());
      await delay(500);
    }
    report.errors = await page.evaluate(() => window.__augitErrors || []); assert.deepEqual(report.errors, []);
    tracked = await processTree(child.pid);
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
    assert.equal(path.dirname(root), path.resolve(os.tmpdir())); assert.ok(path.basename(root).startsWith('Augit-wrap-demand-'));
    await fs.rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }); report.temporaryRemoved = true;
    await fs.mkdir(path.dirname(path.resolve(output)), { recursive: true }); await fs.writeFile(output, JSON.stringify(report, null, 2) + '\n');
    console.log(JSON.stringify(report)); assert.deepEqual(report.survivors, []);
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
