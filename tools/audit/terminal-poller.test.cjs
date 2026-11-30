// 用可控时钟验证退避、即时唤醒、串行读取和停止，不依赖机器实际调度速度。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync('web/src/terminal-poller.js', 'utf8').replace('export function', 'function');
const create = vm.runInNewContext(source + '\ncreateTerminalPoller');

function fixture(read = async () => false) {
  let next = 0, visible = true;
  const timers = new Map();
  const poller = create({ read, visible: () => visible,
    schedule(fn, ms) { timers.set(++next, { fn, ms }); return next; },
    cancel(id) { timers.delete(id); } });
  return { poller, timers, hide: () => { visible = false; },
    interval: () => [...timers.values()][0]?.ms,
    tick: async () => {
      assert.equal(timers.size, 1);
      const [id, timer] = [...timers][0]; timers.delete(id);
      await timer.fn();
    } };
}

test('空闲退避有上限；隐藏时进一步退避；唤醒立即排队', async () => {
  const f = fixture();
  assert.equal(f.interval(), 0);
  await f.tick(); assert.equal(f.interval(), 120);
  await f.tick(); assert.equal(f.interval(), 240);
  await f.tick(); assert.equal(f.interval(), 240);
  f.hide();
  await f.tick(); assert.equal(f.interval(), 960);
  await f.tick(); assert.equal(f.interval(), 1000);
  f.poller.wake(); assert.equal(f.interval(), 0);
  f.poller.stop(); assert.equal(f.timers.size, 0);
});

test('持续输出和积压即使隐藏也保持原有60毫秒吞吐', async () => {
  const f = fixture(async () => true);
  f.hide();
  for (let n = 0; n < 6; n++) { await f.tick(); assert.equal(f.interval(), 60); }
  f.poller.stop();
});

test('慢读取期间多次唤醒只补一次；停止后迟到完成不会复活定时器', async () => {
  let release, reads = 0;
  const f = fixture(() => { reads++; return new Promise(resolve => { release = resolve; }); });
  const first = f.tick();
  f.poller.wake(); f.poller.wake();
  assert.equal(f.timers.size, 0); assert.equal(reads, 1);
  release(false); await first;
  assert.equal(f.interval(), 0);
  const second = f.tick();
  f.poller.stop(); f.poller.wake();
  release(true); await second;
  assert.equal(reads, 2); assert.equal(f.timers.size, 0);
});
