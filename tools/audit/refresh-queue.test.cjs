const { test } = require('node:test');
const assert = require('node:assert/strict');
const queueModule = import('../../web/src/refresh-queue.js');
const turn = () => new Promise(resolve => setImmediate(resolve));

test('串行读取，期间通知只补读一次且不把旧结果交给新通知', async () => {
  const { createRefreshQueue } = await queueModule;
  const calls = [];
  const queue = createRefreshQueue(value => new Promise(resolve => calls.push({ value, resolve })));
  const first = queue('第一批');
  await turn();
  const next = queue('第二批');
  const last = queue('第三批');
  await turn();
  assert.equal(calls.length, 1);
  calls[0].resolve('旧结果');
  assert.equal(await first, '旧结果');
  await turn();
  assert.equal(calls.length, 2);
  assert.equal(calls[1].value, '第三批');
  calls[1].resolve('新结果');
  assert.deepEqual(await Promise.all([next, last]), ['新结果', '新结果']);
});

test('失败不锁死队列，独立队列不相互等待', async () => {
  const { createRefreshQueue } = await queueModule;
  let reject;
  const queue = createRefreshQueue(value => value === 1
    ? new Promise((_, no) => { reject = no; }) : value);
  const failed = assert.rejects(queue(1), /失败/);
  await turn();
  const other = createRefreshQueue(value => value);
  assert.equal(await other(3), 3);
  const next = queue(2);
  reject(Error('失败'));
  await failed;
  assert.equal(await next, 2);
});
