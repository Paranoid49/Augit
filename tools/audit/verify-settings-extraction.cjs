// 对照拆分前源码，验证共享字体、图标和设置模板的提取未改变静态页面。
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const http = require('node:http');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const { createHash } = require('node:crypto');

async function main() {
  const [modulePath, output] = process.argv.slice(2);
  const { chromium } = require(modulePath);
  const base = path.resolve(__dirname, '../../docs/ux-mockups');
  const cache = new Map();
  const server = http.createServer(async (request, response) => {
    try {
      const url = new URL(request.url, 'http://localhost');
      const [, version, ...parts] = url.pathname.split('/');
      const relative = parts.join('/');
      const file = path.resolve(base, relative);
      assert.ok(file.startsWith(base + path.sep));
      let data;
      if (version === 'before' && (relative.endsWith('.html') || relative === 'mockup.js')) {
        if (!cache.has(relative)) cache.set(relative, execFileSync('git', ['show', `64b3dd2:docs/ux-mockups/${relative}`], { maxBuffer: 4000000, windowsHide: true }));
        data = cache.get(relative);
      } else data = await fs.readFile(file);
      response.setHeader('Content-Type', ({ '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css' })[path.extname(file)] || 'application/octet-stream');
      response.end(data);
    } catch { response.writeHead(404); response.end(); }
  });
  let browser;
  const results = [];
  try {
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    browser = await chromium.launch({ executablePath: process.env.AUGIT_BROWSER_EXECUTABLE, headless: true });
    for (const theme of ['light', 'dark']) for (const scene of ['main-project', 'text-viewer', 'settings', 'settings-dirty']) {
      const shots = [], menus = [];
      for (const version of ['before', 'after']) {
        const page = await browser.newPage({ viewport: { width: 1180, height: 760 } });
        const errors = []; page.on('pageerror', error => errors.push(error.message));
        try {
          await page.goto(`http://127.0.0.1:${server.address().port}/${version}/${scene}.html?theme=${theme}&ui-size=13`);
          await page.waitForSelector('body[data-typography-preview="ready"]');
          await page.evaluate(() => document.fonts.ready);
          shots.push(createHash('sha256').update(await page.screenshot({ animations: 'disabled', caret: 'hide' })).digest('hex'));
          if (scene === 'main-project') {
            await page.locator('[data-action="menu"]').click();
            menus.push(await page.evaluate(() => ({ items: document.querySelectorAll('.main-menu-entry').length, menuToggle: document.querySelectorAll('[data-action="menu"]').length })));
          }
          assert.deepEqual(errors, []);
        } finally { await page.close(); }
      }
      assert.equal(shots[0], shots[1], `${theme}/${scene} 像素必须一致`);
      assert.deepEqual(menus[0], menus[1]);
      results.push({ theme, scene, sha256: shots[0], menus });
    }
    if (output) await fs.writeFile(output, JSON.stringify(results, null, 2) + '\n');
    console.log(`拆分前后 ${results.length} 个场景像素一致。`, JSON.stringify(results));
  } finally { await browser?.close(); await new Promise(resolve => server.close(resolve)); }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
