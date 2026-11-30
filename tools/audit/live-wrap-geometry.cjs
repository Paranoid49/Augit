// 用完整行布局作几何参照；全文选择仍按逻辑模型验证，不把节点数当正确性证明。
const assert = require('node:assert/strict');
module.exports = async ({ openScene, check }) => {
  const { page } = await openScene('scene=main-project&theme=dark');
  try {
    const result = await page.evaluate(async () => {
      const frame = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const lines = Array.from({ length: 400 }, (_, i) => `${i + 1}: ` + ['中文与English混排🙂 ', 'x\ty  z ', 'word '.repeat(5), ''][i % 4].repeat(1 + i % 13));
      lines[199] = '超长单行 '.repeat(1800) + 'unique-target';
      const text = lines.join('\n');
      const make = left => {
        const view = document.createElement('div'); view.className = 'code-view wrap';
        view.style.cssText = `position:fixed;left:${left}px;top:40px;width:430px;height:330px;z-index:20000;--code-gutter-width:51px;--code-line-height:22px`;
        document.body.append(view); return view;
      };
      const reference = make(20), view = make(500);
      reference.innerHTML = '<div class="code-lines">' + liveLineViews(text) + '</div>';
      const controller = window.__augitLargeTextView.mount(view, text);
      await document.fonts.ready; controller.refreshMetrics(); await frame();
      const actual = [], expected = [];
      for (const rowIndex of [1, 4, 12, 79, 199, 200, 299, 400]) {
        controller.revealLine(rowIndex); await frame();
        const row = controller.rowForLine(rowIndex);
        actual.push(row.getBoundingClientRect().height);
        expected.push(reference.querySelector(`[data-line="${rowIndex}"]`).getBoundingClientRect().height);
      }
      const at = text.indexOf('unique-target');
      controller.setFind([{ start: at, length: 13 }], 0); controller.revealOffset(at); await frame();
      const hit = view.querySelector('.find-current').getBoundingClientRect(), box = view.getBoundingClientRect();
      const findVisible = hit.top >= box.top - 1 && hit.bottom <= box.bottom + 1;
      controller.revealLine(299); await frame();
      const topLine = () => [...view.querySelectorAll('.code-line')].filter(row => row.getBoundingClientRect().bottom > view.getBoundingClientRect().top + 1).sort((a,b) => +a.dataset.line - +b.dataset.line)[0];
      const before = +topLine().dataset.line;
      view.style.width = '300px'; await frame(); await frame();
      const after = +topLine().dataset.line;
      const fontAnchor = after;
      view.style.setProperty('--augit-code-size', '17px');
      view.style.setProperty('--code-line-height', '24px');
      controller.refreshMetrics(); await frame();
      const afterFont = +topLine().dataset.line;
      controller.setSelection(15, at + 13);
      const selected = controller.selectedText();
      view.classList.remove('wrap'); controller.refreshMetrics();
      const preserved = selected === controller.selectedText();
      view.classList.add('wrap'); controller.refreshMetrics();
      const transfer = new DataTransfer();
      view.dispatchEvent(new ClipboardEvent('copy', { clipboardData: transfer, bubbles: true, cancelable: true }));
      controller.revealLine(400); await frame();
      view.scrollTop = view.scrollHeight; await frame(); await frame();
      const last = controller.rowForLine(400)?.getBoundingClientRect();
      const lastVisible = !!last && last.bottom <= view.getBoundingClientRect().bottom + 1;
      const rows = view.querySelectorAll('.code-line').length;
      const output = { actual, expected, findVisible, hit: {top:hit.top,bottom:hit.bottom}, viewport:{top:box.top,bottom:box.bottom}, before, after, fontAnchor, afterFont, preserved, copied: transfer.getData('text/plain') === text.slice(15, at + 13), lastVisible, rows };
      controller.destroy(); view.remove(); reference.remove();
      return output;
    });
    assert.deepEqual(result.actual, result.expected);
    check('软换行混排、Tab、空行及超长行高度与完整DOM一致', true);
    assert.ok(result.findVisible, JSON.stringify(result));
    check('跨多屏的超长单行按命中字符定位', true);
    assert.equal(result.before, result.after);
    assert.equal(result.fontAnchor, result.afterFont);
    assert.ok(result.preserved && result.copied);
    assert.ok(result.lastVisible && result.rows < 120);
    check('调整宽度和字体保持阅读行、切换保留全文选择、末行可达与复制准确', true);
    const drag = await page.evaluate(() => {
      const view = document.createElement('div'); view.className = 'code-view wrap';
      view.style.cssText = 'position:fixed;left:10px;top:10px;width:420px;height:380px;z-index:20000';
      document.body.append(view);
      const text = 'abcdefghijklmno '.repeat(30) + '\n最后一行';
      const controller = window.__augitLargeTextView.mount(view, text);
      const point = offset => {
        const body = controller.rowForLine(1).querySelector('.virtual-line-text');
        const node = document.createTreeWalker(body, NodeFilter.SHOW_TEXT).nextNode();
        const range = document.createRange(); range.setStart(node, offset); range.setEnd(node, offset + 1);
        const rect = range.getBoundingClientRect(); return { clientX: rect.left + .1, clientY: (rect.top + rect.bottom) / 2 };
      };
      const start = point(5), end = point(90);
      view.dispatchEvent(new PointerEvent('pointerdown', { ...start, button: 0, pointerId: 1, isPrimary: true, bubbles: true }));
      view.dispatchEvent(new PointerEvent('pointermove', { ...end, button: 0, pointerId: 1, isPrimary: true, bubbles: true }));
      view.dispatchEvent(new PointerEvent('pointerup', { ...end, button: 0, pointerId: 1, isPrimary: true, bubbles: true }));
      const result = { selected: controller.selectedText(), expected: text.slice(5, 90), crossesWrap: end.clientY > start.clientY };
      controller.destroy(); view.remove(); return result;
    });
    assert.ok(drag.crossesWrap); assert.equal(drag.selected, drag.expected);
    check('跨软换行的指针拖选对应原文字符偏移', true);
  } finally { await page.close(); }
};
