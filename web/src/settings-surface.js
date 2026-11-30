import { invoke, subscribe } from "./bridge.js";
import { createSettingsController } from "./settings-controller.js";
window.__augitSettingsSurface = true;
const { switchSettingsPage, loadSettings, openSettingsDialog, closeSettingsDialog, applyPageTheme,
  previewThemeName, currentSettingsSession, setSettingsWritePending } = createSettingsController();
// 独立设置仅装配共享表单，不加载工作区、历史、标签、终端或文件监听。
async function bootSettingsSurface() {
  document.body.dataset.settingsSurface = 'true';
  window.__augitLive = {settings:await invoke('settings/read'), settingsDraft:{}, settingsPage:'appearance', layout:{}, tabs:[]};
  document.getElementById('app').innerHTML = '<main class="augit-window settings-surface"></main>';
  openSettingsDialog();
  document.querySelector('.settings-window .dialog').dataset.nativeWindow='true';
  // 复用本次开窗刚读取的配置；普通回读和关闭通知仍从宿主取得最新值。
  await loadSettings(() => true, window.__augitLive.settings);
  // 独立页只有一个模态；搜索先在 window 捕获 Esc，空查询再关窗。
  document.addEventListener('keydown', event => {
    if (event.key === 'Escape' && !event.defaultPrevented && !event.isComposing && event.keyCode !== 229) {
      event.preventDefault(); closeSettingsDialog();
    }
  }, true);
  subscribe('settings/cancel',()=>closeSettingsDialog());
  subscribe('theme/changed',payload=>{if((window.__augitLive.settingsDraft.theme||window.__augitLive.settings.theme)==='System')applyPageTheme(payload.theme);});
  subscribe('settings/write-idle',()=>{if(currentSettingsSession()?.status!=='saving')setSettingsWritePending(false);});
  document.addEventListener('pointerdown',event=>{
    if(event.button===0&&event.target.closest('.dialog-header')&&!event.target.closest('button,a,input,select')) {
      event.preventDefault();void invoke('window/settings-drag').catch(()=>{});
    }
  },true);
  await document.fonts.ready;
  applyPageTheme(previewThemeName(window.__augitLive.settings.theme));
  // 原生窗尚未显示，不能等待可能被浏览器暂停的动画帧；字体和同步布局就绪后交给宿主显示。
  document.querySelector('.settings-dialog').getBoundingClientRect();
  const ready=await invoke('window/settings-ready',{},0);
  setSettingsWritePending(ready.saving===true);
  if (ready.preloaded) {
    // 原生层已把设置窗隐藏在后台构建完成；用户点击齿轮时由宿主直接显示，
    // 不再等待一次 WebView2 冷启动和 settings-present 往返。
    window.__augitSettingsPreloaded = true;
    window.__augitReady = true;
    return;
  }
  if(['appearance','file-view','git','terminal'].includes(ready.page))switchSettingsPage(ready.page);
  // 搜索焦点也会改变合成表面，须纳入宿主最后一次渲染确认，不能在揭示后补做。
  document.querySelector('[data-settings-filter]')?.focus({preventScroll:true});
  // 隐藏窗口的动画帧会被节流；由宿主等待一次真实表面渲染后再揭示。
  await invoke('window/settings-present',{},0);
  window.__augitReady=true;
}


try { await bootSettingsSurface(); }
catch (error) {
  window.__augitError = 'settings-boot:' + String(error?.stack || error);
  void invoke('window/settings-failed', {}, 0).catch(() => {});
}
