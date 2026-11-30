// 空闲读取逐步退避；有输出、积压或用户输入时恢复低延迟，始终只有一个在途读取。
export function createTerminalPoller({ read, visible, schedule = setTimeout, cancel = clearTimeout }) {
  let timer = null;
  let stopped = false;
  let reading = false;
  let urgent = false;
  let emptyReads = 0;

  const queue = delay => {
    if (stopped) return;
    if (timer !== null) cancel(timer);
    timer = schedule(tick, delay);
  };
  const tick = async () => {
    timer = null;
    if (stopped || reading) return;
    reading = true;
    let busy = false;
    try { busy = await read(); }
    finally {
      reading = false;
      if (!stopped) {
        emptyReads = busy ? 0 : Math.min(emptyReads + 1, 5);
        const interval = busy ? 60 : Math.min(60 * 2 ** emptyReads, visible() ? 240 : 1000);
        queue(urgent ? 0 : interval);
        urgent = false;
      }
    }
  };
  queue(0);
  return {
    wake() {
      if (stopped) return;
      emptyReads = 0;
      if (reading) urgent = true;
      else queue(0);
    },
    stop() {
      stopped = true;
      if (timer !== null) cancel(timer);
      timer = null;
    },
  };
}
