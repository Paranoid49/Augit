// 不访问网络：模拟资源完成/失败，验证共享加载与失败重试的实际状态变化。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function fixture() {
  const elements = [];
  const window = {};
  const document = { createElement: tag => ({ tag, remove() { this.removed = true; } }),
    head: { appendChild(element) { elements.push(element); } } };
  const source = fs.readFileSync('web/src/terminal-loader.js', 'utf8')
    .replace('export function', 'function').replaceAll('import.meta.url', "'https://augit/src/terminal-loader.js'");
  const context = vm.createContext({ window, document, URL });
  vm.runInContext(source + '\nglobalThis.load = loadTerminalAssets;', context);
  return { window, elements, load: context.load };
}
const tick = () => new Promise(resolve => setImmediate(resolve));

test('未使用时零资源；并发使用共享一次加载；成功后不重载', async () => {
  const f = fixture();
  assert.equal(f.elements.length, 0);
  const a = f.load();
  assert.equal(a, f.load());
  assert.equal(f.elements.length, 1);
  assert.match(f.elements[0].href, /xterm\.css$/);
  f.elements[0].onload(); await tick();
  assert.equal(f.elements.length, 2);
  f.window.Terminal = class {};
  f.elements[1].onload(); await tick();
  f.window.FitAddon = { FitAddon: class {} };
  f.elements[2].onload();
  await a;
  await f.load();
  assert.equal(f.elements.length, 3);
});

test('脚本失败清理节点；重试复用已成功的样式和主库', async () => {
  const f = fixture();
  const first = f.load();
  f.elements[0].onload(); await tick();
  f.window.Terminal = class {};
  f.elements[1].onload(); await tick();
  const rejected = assert.rejects(first, /Cannot load terminal/);
  f.elements[2].onerror(); await rejected;
  assert.equal(f.elements[2].removed, true);
  const retry = f.load();
  assert.match(f.elements[3].src, /addon-fit\.js$/);
  f.window.FitAddon = { FitAddon: class {} };
  f.elements[3].onload(); await retry;
  assert.equal(f.elements.length, 4);
});
