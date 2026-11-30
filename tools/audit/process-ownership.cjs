// Windows 的父 PID 会在父进程退出后保留，且 PID 可以复用；创建时间必须沿父子链递增。
function ownedProcessRows(rows, rootId) {
  const root = rows.find(row => row.id === rootId);
  if (!root) return [];
  const owned = new Map([[root.id, root]]);
  const queue = [root];
  while (queue.length) {
    const parent = queue.shift();
    for (const row of rows) {
      if (owned.has(row.id) || row.parent !== parent.id) continue;
      if (BigInt(row.started) < BigInt(parent.started)) continue;
      owned.set(row.id, row);
      queue.push(row);
    }
  }
  return [...owned.values()];
}
module.exports = { ownedProcessRows };
