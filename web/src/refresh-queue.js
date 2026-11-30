// 同一类刷新串行执行；在途通知合并成下一次读取，不复用通知到达之前的旧结果。
export function createRefreshQueue(read) {
  let running = false;
  let pending = null;
  const drain = async () => {
    if (running) return;
    running = true;
    try {
      while (pending) {
        const batch = pending;
        pending = null;
        try {
          const result = await read(batch.value);
          for (const waiter of batch.waiters) waiter.resolve(result);
        } catch (error) {
          for (const waiter of batch.waiters) waiter.reject(error);
        }
      }
    } finally { running = false; }
  };
  return value => new Promise((resolve, reject) => {
    if (!pending) pending = { value, waiters: [] };
    pending.value = value;
    pending.waiters.push({ resolve, reject });
    // 同一轮事件的通知也可以合并，不创建常驻定时器。
    queueMicrotask(drain);
  });
}
