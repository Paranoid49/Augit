const { test } = require('node:test');
const assert = require('node:assert/strict');
const { ownedProcessRows } = require('./process-ownership.cjs');
const row = (id, parent, started) => ({ id, parent, started: String(started) });

test('只归属真实父子链，PID 复用不能引入之前存在的应用及其后代', () => {
  const rows = [row(10, 1, 300), row(20, 10, 310), row(30, 20, 320),
    row(40, 20, 100), row(50, 40, 330), row(60, 1, 340)];
  assert.deepEqual(ownedProcessRows(rows, 10).map(p => p.id), [10, 20, 30]);
  assert.deepEqual(ownedProcessRows(rows, 999), []);
});

test('纳秒级时间戳以整数比较，不能舍入后把旧进程当成新子进程', () => {
  const rows = [row(1, 0, '639316149736966139'), row(2, 1, '639316149736966138'),
    row(3, 1, '639316149736966140')];
  assert.deepEqual(ownedProcessRows(rows, 1).map(p => p.id), [1, 3]);
});
