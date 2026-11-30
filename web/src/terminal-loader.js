// 只在首次打开终端时加载浏览器资源；多个标签共享在途请求，失败后允许重试。
let loading = null;
let stylesheetReady = false;

function loadElement(tag, attributes) {
  return new Promise((resolve, reject) => {
    const element = document.createElement(tag);
    Object.assign(element, attributes);
    element.onload = () => resolve();
    element.onerror = () => {
      element.remove();
      reject(new Error('Cannot load terminal resources. Please reopen the terminal to retry.'));
    };
    document.head.appendChild(element);
  });
}

export function loadTerminalAssets() {
  if (loading) return loading;
  loading = (async () => {
    if (!stylesheetReady) {
      await loadElement('link', { rel: 'stylesheet', href: new URL('../vendor/xterm/xterm.css', import.meta.url).href });
      stylesheetReady = true;
    }
    if (typeof window.Terminal !== 'function') {
      await loadElement('script', { src: new URL('../vendor/xterm/xterm.js', import.meta.url).href });
    }
    if (typeof window.FitAddon?.FitAddon !== 'function') {
      await loadElement('script', { src: new URL('../vendor/xterm/addon-fit.js', import.meta.url).href });
    }
    if (typeof window.Terminal !== 'function' || typeof window.FitAddon?.FitAddon !== 'function') {
      throw new Error('Terminal resources are unavailable. Please reopen the terminal to retry.');
    }
  })().catch(error => {
    loading = null;
    throw error;
  });
  return loading;
}
