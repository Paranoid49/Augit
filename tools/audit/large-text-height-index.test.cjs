// 高度索引与朴素前缀和对照，覆盖边界、随机校正和连续位置映射。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync('web/src/large-text-view.js', 'utf8');
const declaration = source.slice(source.indexOf('  class HeightIndex'), source.indexOf('  function normalizeText'));
const HeightIndex = vm.runInNewContext(`${declaration}; HeightIndex`);
test('变高索引在随机更新后与真实前缀和一致', () => {
  const values = Array.from({ length: 129 }, (_, i) => 18 * (1 + i % 7));
  const index = new HeightIndex(values);
  for (let round = 0; round < 200; round++) {
    const row = round * 71 % values.length;
    values[row] = 18 * (1 + round % 13);
    index.set(row, values[row]);
    let top = 0;
    for (let i = 0; i < values.length; i++) {
      assert.equal(index.top(i), top);
      assert.equal(index.lineAt(top), i);
      assert.equal(index.lineAt(top + values[i] - .5), i);
      top += values[i];
    }
    assert.equal(index.top(values.length), top);
    assert.equal(index.lineAt(top + 999), values.length - 1);
  }
});
