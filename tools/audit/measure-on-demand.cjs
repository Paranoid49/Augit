// 使用正式便携目录、独立配置和 profile 测量启动、终端与进程树；CDP 数据只作诊断。
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const net = require('node:net');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { spawn, execFile } = require('node:child_process');
const execute = require('node:util').promisify(execFile);
const { waitAsyncCondition } = require('./wait-async-condition.cjs');
const { ownedProcessRows } = require('./process-ownership.cjs');
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));

async function powershell(script) {
  return (await execute('powershell.exe', ['-NoProfile', '-Command', script], {
    windowsHide: true, timeout: 20000, maxBuffer: 4 * 1024 * 1024,
  })).stdout.trim();
}

async function processTree(root) {
  const output = await powershell(`$rows=@(foreach($item in (Get-CimInstance Win32_Process)){
    $p=Get-Process -Id $item.ProcessId -ErrorAction SilentlyContinue;if($p -and $p.StartTime){
      [pscustomobject]@{id=$p.Id;parent=$item.ParentProcessId;name=$p.ProcessName;started=$p.StartTime.ToUniversalTime().Ticks.ToString();workingSet=$p.WorkingSet64;privateBytes=$p.PrivateMemorySize64;cpu=$p.TotalProcessorTime.TotalSeconds}}});
    ConvertTo-Json -InputObject $rows -Compress`);
  return ownedProcessRows(JSON.parse(output || '[]'), root);
}

async function survivingProcesses(rows) {
  if (!rows.length) return [];
  const conditions = rows.map(p => `($p.Id -eq ${p.id} -and $p.StartTime.ToUniversalTime().Ticks.ToString() -eq '${p.started}')`).join(' -or ');
  const result = await powershell(`$rows=@(Get-Process -Id ${rows.map(p => p.id).join(',')} -ErrorAction SilentlyContinue | ForEach-Object {$p=$_;if(${conditions}){$p.Id}});ConvertTo-Json -InputObject $rows -Compress`);
  return JSON.parse(result || '[]');
}

async function main() {
  const [modulePath, executable, workspace, reportPath, count = '3', webRoot] = process.argv.slice(2);
  assert.ok(modulePath && executable && workspace && reportPath, '需要 Playwright、exe、工作区、报告文件及可选轮数');
  const { chromium } = require(modulePath);
  const runs = Number(count);
  assert.ok(Number.isInteger(runs) && runs > 0 && runs <= 20);
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'Augit-on-demand-'));
  const report = { environment: { platform: os.platform(), release: os.release(), cpu: os.cpus()[0]?.model,
    executable: path.resolve(executable), webRoot: webRoot ? path.resolve(webRoot) : null, workspace: path.resolve(workspace), cdp: true,
    note: '工作集含共享页，Private Bytes 不是 USS；就绪由 CDP 观测，不等同屏幕首帧。' }, runs: [] };
  try {
    report.sourceHashes = {};
    const web = webRoot ? path.resolve(webRoot) : path.join(path.dirname(path.resolve(executable)), 'web');
    for (const file of ['index.html', 'src/live-data.js', 'src/mockup.js', 'src/mockup.css', 'src/bridge.js', 'src/terminal-loader.js', 'src/terminal-poller.js']) {
      try { report.sourceHashes[file] = createHash('sha256').update(await fs.readFile(path.join(web, file))).digest('hex'); }
      catch (error) { if (error.code !== 'ENOENT') throw error; }
    }
    report.environment.executableSha256 = createHash('sha256').update(await fs.readFile(executable)).digest('hex');
    for (let run = 0; run < runs; run++) {
      const server = net.createServer();
      await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
      const port = server.address().port;
      await new Promise(resolve => server.close(resolve));
      const temporary = path.join(root, String(run));
      await fs.mkdir(temporary);
      const sample = { run, port, cleanup: {} };
      report.runs.push(sample);
      let child, browser, page, tracked = [];
      const started = performance.now();
      try {
        child = spawn(path.resolve(executable), ['--workspace', path.resolve(workspace),
          '--settings-file', path.join(temporary, 'settings.json'), '--user-data-folder', path.join(temporary, 'profile'),
          '--browser-args', `--remote-debugging-port=${port}`,
          ...(webRoot ? ['--web-root', path.resolve(webRoot)] : [])], { windowsHide: true, stdio: 'ignore' });
        sample.pid = child.pid;
        let spawnError;
        child.on('error', error => { spawnError = error; });
        await waitAsyncCondition(async () => {
          if (spawnError) throw spawnError;
          if (child.exitCode !== null) throw new Error('启动期间退出：' + child.exitCode);
          try {
            const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(500) })).json();
            return targets.some(target => target.url.includes('/index.html'));
          } catch { return false; }
        }, { timeout: 45000, polling: 30, label: 'CDP 目标' });
        browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
        await waitAsyncCondition(async () => {
          page = browser.contexts().flatMap(context => context.pages()).find(p => p.url().includes('/index.html'));
          return !!page;
        });
        await page.waitForFunction(() => window.__augitReady === true);
        sample.readyMs = performance.now() - started;
        await page.waitForFunction(() => window.__augitGitReady === true && window.__augitHistoryReady === true, null, { timeout: 45000 });
        sample.gitReadyMs = performance.now() - started;
        sample.page = await page.evaluate(() => ({ marks: window.__augitMarks,
          timing: performance.getEntriesByType('navigation').map(n => n.toJSON()),
          startup: performance.getEntriesByType('mark').filter(m => m.name.startsWith('augit-')).map(m => ({ name: m.name, start: m.startTime })),
          paint: performance.getEntriesByType('paint').map(p => ({ name: p.name, start: p.startTime })),
          terminalLoaded: typeof window.Terminal === 'function', nodes: document.querySelectorAll('*').length,
          resources: performance.getEntriesByType('resource').map(r => ({ name: r.name.split('/').pop(), start: r.startTime, duration: r.duration, bytes: r.decodedBodySize })),
          errors: window.__augitErrors || [] }));
        assert.deepEqual(sample.page.errors, []);
        await delay(1500);
        tracked = await processTree(child.pid);
        sample.idleProcesses = tracked;
        await page.evaluate(() => {
          window.__perfTerminalReads = 0;
          const original = chrome.webview.postMessage.bind(chrome.webview);
          chrome.webview.postMessage = payload => {
            const request = typeof payload === 'string' ? JSON.parse(payload) : payload;
            if (request.method === 'terminal/read') window.__perfTerminalReads++;
            return original(payload);
          };
        });
        const terminalStart = performance.now();
        await page.locator('.tool-rail [data-tool="terminal"]').click();
        await page.waitForFunction(() => window.__augitTerminalReady === true);
        sample.terminalReadyMs = performance.now() - terminalStart;
        await page.locator('.xterm-helper-textarea').pressSequentially('echo AUGIT_PERF_READY', { delay: 5 });
        await page.locator('.xterm-helper-textarea').press('Enter');
        await waitAsyncCondition(async () => page.evaluate(async () => {
          const { invoke } = await import('./src/bridge.js');
          const output = await invoke('terminal/read', { sessionId: window.__augitLive.activeTerminalId, offset: 0 });
          return output.data.includes('AUGIT_PERF_READY');
        }));
        await delay(500);
        const readCount = () => page.evaluate(() => window.__perfTerminalReads);
        let before = await readCount();
        await delay(3000);
        sample.visibleIdleReads3s = await readCount() - before;
        await page.locator('.terminal-tool [aria-label="Hide Terminal"]').click();
        await page.waitForFunction(() => !document.querySelector('.terminal-tool'));
        await delay(1000);
        before = await readCount();
        await delay(3000);
        sample.hiddenIdleReads3s = await readCount() - before;
        await page.locator('.tool-rail [data-tool="terminal"]').click();
        await page.waitForSelector('.terminal-view .xterm');
        sample.terminalProcesses = await processTree(child.pid);
        tracked = [...new Map([...tracked, ...sample.terminalProcesses].map(p => [p.id, p])).values()];
        const close = performance.now();
        await page.evaluate(() => { void import('./src/bridge.js').then(m => m.invoke('window/close')); });
        await waitAsyncCondition(async () => child.exitCode !== null, { timeout: 15000, label: '正常退出' });
        sample.closeMs = performance.now() - close;
        sample.exitCode = child.exitCode;
        assert.equal(child.exitCode, 0);
      } catch (error) {
        sample.failureState = await page?.evaluate(() => ({ marks: window.__augitMarks,
          error: window.__augitError, errors: window.__augitErrors, body: document.body.innerText.slice(-1800),
          git: window.__augitGitReady, history: window.__augitHistoryReady })).catch(() => null);
        sample.error = String(error.stack || error);
        throw error;
      } finally {
        if (child?.pid && child.exitCode === null) {
          tracked = [...new Map([...tracked, ...await processTree(child.pid)].map(p => [p.id, p])).values()];
          await page?.evaluate(() => { void import('./src/bridge.js').then(m => m.invoke('window/close')); }).catch(() => {});
          try { await waitAsyncCondition(async () => child.exitCode !== null, { timeout: 10000 }); } catch {
            sample.cleanup.forced = true;
            // 不使用 taskkill /T：旧父 PID 也可能混入其他应用，只结束本次直接创建的进程。
            child.kill();
          }
        }
        await browser?.close().catch(() => {});
        let survivors = await survivingProcesses(tracked);
        if (survivors.length) {
          await delay(1000);
          survivors = await survivingProcesses(tracked);
        }
        sample.cleanup.survivors = survivors;
        assert.deepEqual(survivors, [], '正常退出后仍有本实例子进程');
        console.log(JSON.stringify(sample));
      }
    }
  } finally {
    assert.equal(path.dirname(root), path.resolve(os.tmpdir()));
    assert.ok(path.basename(root).startsWith('Augit-on-demand-'));
    await fs.rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    report.temporaryRemoved = true;
    await fs.mkdir(path.dirname(path.resolve(reportPath)), { recursive: true });
    await fs.writeFile(reportPath, JSON.stringify(report, null, 2) + '\n');
  }
}

module.exports = { processTree, survivingProcesses };
if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });
