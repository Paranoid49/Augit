// 主窗与独立设置共用草稿、搜索和保存状态；入口只注入各自的窗口副作用。
import { invoke } from "./bridge.js";
import { uiMessage } from "./ui-text.js";
export function createSettingsController({
  rememberDialogFocus = () => {}, restoreDialogFocus = () => {}, closeLiveOverlay = () => {},
  refreshTerminalTypography = () => {}, applySavedPanelSizes = () => {},
  refreshCommitGraphGeometry = () => {},
} = {}) {
/** 读取设置并挂上保存动作。 */
async function loadSettings(canApply = () => true, initialSettings) {
  try {
    const settings = initialSettings ?? await invoke("settings/read", {}, 15000);
    const live = window.__augitLive;
    if (live && settings && canApply()) {
      // 无修改的OK也会回读设置；字体未变时不能重复度量整页并触发背景截图。
      const typographyChanged = !window.__augitSettingsReady || !live.settings
        || ['fontSize','codeFontSize','textFontFamily','monospaceFontFamily'].some(key => live.settings[key] !== settings[key]);
      // 默认终端设置只影响之后新建的标签；已经打开的会话保持原 Shell，不能被设置保存操作关闭。
      live.settings = settings;
      // 分支面板「显示标签」（权威 `git.branches.show.tags`，默认 true）：从持久化设置恢复，
      // 而不是每次启动都回到默认值。
      live.logRefShowTags = settings.showGitBranchesTags !== false;
      // 分支面板「按目录分组」（权威 `git.branches.group.by.directory`，默认 true）：同上。
      live.logRefGroupByDirectory = settings.groupBranchesByDirectory !== false;
      // 大文件只读预览的警告横幅「不再显示」（权威 `PropertiesComponent` 的
      // `large.file.editor.notification.disabled`，`LargeFileNotificationProvider.java:38-58`）。
      live.hideLargeFileWarning = settings.hideLargeFileWarning === true;
      // 字体设置只改变显示（规格 §7.14）：先按字体算出各区域的度量，再夹取已保存的面板尺寸。
      const typographyKey = JSON.stringify(['fontSize','codeFontSize','textFontFamily','monospaceFontFamily'].map(key => settings[key]));
      let typographyTask = live.settingsTypographyTask;
      if (typographyTask?.key !== typographyKey) typographyTask = null;
      if (!typographyTask && typographyChanged && typeof applyTypographyPreview === "function") {
        window.__augitSettingsReady = false;
        typographyTask = { key: typographyKey, promise: applyTypographyPreview() };
        live.settingsTypographyTask = typographyTask;
      }
      if (typographyTask) {
        // committed与closed可在同一次字体等待中连续到达；同配置共享等待，不能提前恢复面板。
        try { await typographyTask.promise; }
        finally { if (live.settingsTypographyTask === typographyTask) delete live.settingsTypographyTask; }
      }
      // 字体加载期间可能已应用更新的回读；旧续接不能再恢复旧面板或标记就绪。
      if (!canApply() || window.__augitLive !== live || live.settings !== settings) return;
      refreshTerminalTypography();
      applySavedPanelSizes(settings);
      window.__augitSettingsReady = true;
    }
  } catch (error) {
    if (canApply()) window.__augitError = "load-settings:" + String(error && error.message || error);
  }
}

/**
 * 收集设置窗口里带 data-setting 的字段并写回。
 * 只提交界面上真实存在的字段，未出现的字段由宿主保留原值。
 */
let settingsSession = null;
let settingsSessionSequence = 0;
let settingsWritePending = false;

/** 每次打开独立归属草稿与应答；节点重绘不改变会话身份。 */
function currentSettingsSession() {
  const dialog = document.querySelector('.settings-window .dialog, .dialog-xl:has(.settings-layout)');
  if (!dialog) return null;
  if (settingsSession?.dialog !== dialog) {
    settingsSession = { id: ++settingsSessionSequence, dialog, status: 'draft' };
  }
  return settingsSession;
}

function isCurrentSettingsSession(session) {
  return session === settingsSession && session?.dialog.isConnected;
}

/** 保存期间冻结本会话修改；取消只关窗，已发出的持久化继续等待宿主。 */
function syncSettingsBusy() {
  const session = currentSettingsSession();
  if (!session) return;
  const saving = session.status === 'saving';
  session.dialog.setAttribute('aria-busy', String(saving));
  session.dialog.dataset.settingsState = session.status;
  for (const field of session.dialog.querySelectorAll('.settings-layout input, .settings-layout select, .settings-layout button')) {
    if (saving) {
      if (!field.hasAttribute('data-settings-was-disabled')) field.dataset.settingsWasDisabled = String(field.disabled);
      field.disabled = true;
    } else if (field.hasAttribute('data-settings-was-disabled')) {
      field.disabled = field.dataset.settingsWasDisabled === 'true';
      delete field.dataset.settingsWasDisabled;
    }
  }
  for (const button of session.dialog.querySelectorAll('[data-settings-action="save"], [data-settings-action="apply"]')) {
    button.disabled = settingsWritePending || (button.dataset.settingsAction === 'apply' && settingsDirtyPages(window.__augitLive).size === 0);
    button.setAttribute('aria-disabled', String(button.disabled));
  }
}

async function saveSettings(session = currentSettingsSession(), { closeAfterSave = false } = {}) {
  if (!session || settingsWritePending) return null;
  const payload = {};
  // 先把**其它分类**的草稿合并进来：分页后 DOM 里只有当前分类的字段，
  // 只收 DOM 会静默丢掉在别的分类里改过的值。
  const live = window.__augitLive;
  if (live && live.settingsDraft) Object.assign(payload, live.settingsDraft);
  for (const element of document.querySelectorAll("[data-setting]")) {
    const key = element.dataset.setting;
    if (element.type === "number") {
      const value = Number(element.value);
      if (Number.isFinite(value)) payload[key] = value;
    } else {
      payload[key] = element.value;
    }
  }

  settingsWritePending = true;
  session.status = 'saving';
  const feedback = session.dialog.querySelector('.footer-help');
  if (feedback) {
    feedback.textContent = 'Saving settings…';
    feedback.classList.remove('settings-failure');
  }
  syncSettingsBusy();
  try {
    // 持久化超时不等于宿主写入结束，不能因此解锁第二次提交。
    const saved = await invoke("settings/write", payload, 0);
    if (!saved?.saved) throw new Error(saved?.reason || "Settings Could Not Be Saved");
    if (!isCurrentSettingsSession(session)) return saved;
    window.__augitSettingsSaved = true;
    commitThemePreview();
    // 独立窗口确定后即销毁；主窗由committed/closed回读，子窗无需再读配置和度量字体。
    if (!closeAfterSave || !window.__augitSettingsSurface) {
      await loadSettings(() => isCurrentSettingsSession(session));
    }
    if (isCurrentSettingsSession(session)) {
      live.settingsDraft = {};
      session.status = 'saved';
      if (feedback) feedback.textContent = feedback.title = '';
    }
    return saved;
  } catch (error) {
    if (isCurrentSettingsSession(session)) session.status = 'failed';
    throw error;
  } finally {
    settingsWritePending = false;
    syncSettingsBusy();
  }
}

/**
 * 设置窗口的保存动作。
 * 用文档级委托而不是直接绑定按钮：整页重绘会替换对话框节点，
 * 直接绑定会随着节点替换失效（这是本轮实际踩到的问题）。
 * 底栏顺序是「取消 / 应用 / 确定」，只对后两个写回设置。
 */
function bindSettingsSave() {
  if (window.__augitSettingsDelegated) return;
  window.__augitSettingsDelegated = true;
  document.addEventListener("click", (event) => {
    const live = window.__augitLive;
    if (!live || !live.settings) return;
    // 标题栏使用链接式图标；实时设置必须取消本会话，不能落到视觉稿页面导航。
    if (event.target.closest?.('.settings-window .dialog-header [aria-label="Close"]')) {
      event.preventDefault(); event.stopImmediatePropagation(); closeSettingsDialog(); return;
    }
    // 接管范围靠"对话框里有没有 [data-setting] 字段"判定，不靠容器类名：
    // live 设置框是 `.dialog.wide.settings-dialog`，`.dialog-xl` 只存在于视觉稿页面；
    // 只认后者会让真机的保存路径整条静默失效，只认 `[data-settings-action]` 又会让
    // 视觉稿场景（取消/应用/确定 三个无标记按钮）失去唯一的处理者（两次都实测踩到）。
    const button = event.target.closest && event.target.closest(
      ".dialog-footer [data-settings-action], .dialog-footer .secondary-button, .dialog-footer .primary-button");
    if (!button || button.disabled || button.getAttribute('aria-disabled') === 'true') return;
    const dialog = button.closest(".dialog");
    // 实时设置窗里有些分类是**只读**的（File View 只有固定的等宽字体/字号，没有 [data-setting]），
    // 但「确定/取消/应用」仍必须可用；此前只按“有没有可编辑字段”判定承载，导致在 File View
    // 页按 Enter（默认按钮 OK）时整条保存路径静默失效、窗口关不掉。
    const liveSettingsDialog = !!dialog && !!dialog.closest(".settings-window");
    if (!dialog || (!liveSettingsDialog && !dialog.querySelector("[data-setting]"))) return;
    const buttons = [...dialog.querySelectorAll(".dialog-footer .secondary-button, .dialog-footer .primary-button")];
    // live 的两个按钮带显式语义；视觉稿场景退回"第一个（取消）之外都算保存"。
    const isCancel = button.dataset.settingsAction
      ? button.dataset.settingsAction === "cancel"
      : buttons.indexOf(button) === 0;

    event.preventDefault();
    if (isCancel) {
      // 取消 = 全部改动的 configurable `cancel()` 后关窗（权威 `SettingsEditor.cancel()`：
      // 遍历 `filter.context.getModified()` 调 `configurable.cancel()`）。
      closeSettingsDialog();
      return;
    }
    // 「应用」= 写回设置但**不关窗**（权威 `SettingsDialog.createActions()` 里的 Apply 只 `editor.apply()`，
    // 关窗是 OK 的 `applyAndClose()`）；「确定」= 写回后关窗。
    const applyOnly = button.dataset.settingsAction === "apply";
    const session = currentSettingsSession();
    if (settingsWritePending) return;
    void saveSettings(session, { closeAfterSave: !applyOnly })
      .then(() => {
        if (!isCurrentSettingsSession(session)) return;
        if (applyOnly) {
          // 应用后未保存标记与「应用」的可用性都要就地重算（权威在 `updateStatus()` 里做同一件事）。
          syncSettingsDirtyMarkers();
          return;
        }
        closeSettingsDialog();
      })
      .catch((error) => {
        if (!isCurrentSettingsSession(session)) return;
        const reason = String((error && error.message) || error);
        window.__augitError = "save-settings:" + reason;
        showSettingsFailure(reason);
      });
  }, true);
}

/** 把保存失败的原因显示在对话框底栏（复用既有的 footer-help 位，不新增视觉语言）。 */
function showSettingsFailure(reason) {
  const dialog = document.querySelector(".settings-window .dialog")
    || document.querySelector(".dialog.wide.settings-dialog")
    || document.querySelector(".dialog-xl");
  const help = dialog && dialog.querySelector(".dialog-footer .footer-help");
  if (!help) return;
  // 与视觉稿 `settings-save-failure` 逐字一致（像素对照比的是同一段文案），
  // 并满足 §10.2 的三段式：发生了什么 / 哪些状态没有改变 / 可以做什么。
  help.textContent = "Settings were not saved:" + describeFailure(reason, {
    unchanged: "Settings are unchanged. Correct the problem and try again.",
  });
  help.title = help.textContent;
  help.classList.add("settings-failure");
}

/**
 * 设置对话框（规格 §5.3 的模态对话框）。
 *
 * 复用视觉稿的 liveSettingsBody 与既有的保存绑定；
 * 打开期间不重建背景页面，保存后只应用设置本身的影响。
 */
function openSettingsDialog() {
  if (window.__augitSettingsWindowAvailable && !window.__augitSettingsSurface) {
    rememberDialogFocus();
    void invoke('window/settings-open', {page:'appearance'}, 0).catch(error => { window.__augitError = 'settings-open:' + error.message; });
    return;
  }
  const live = window.__augitLive;
  const host = document.querySelector(".augit-window");
  if (!live || !host) return;
  // 呈现交接期间的重复入口复用同一表单，不能关闭重建或清空未保存草稿。
  const existing = document.querySelector('.settings-window .dialog');
  if (existing) {
    if (!existing.contains(document.activeElement)) existing.querySelector('[data-settings-filter]')?.focus({ preventScroll: true });
    return;
  }
  rememberDialogFocus();
  if (!live.settings) {
    window.__augitError = "settings:not-loaded";
    return;
  }

  closeLiveOverlay();
  // 每次打开都从第一个分类开始；草稿只在**本次打开期间**跨分类保留未保存编辑。
  live.settingsPage = "appearance";
  live.settingsBack=[];
  live.settingsForward=[];
  live.settingsDraft = {};
  // 搜索框也每次从空开始（权威 `SearchTextField` 只记历史、不恢复文本）。
  live.settingsFilter = "";
  live.settingsFilterNoHits = false;
  const layer = document.createElement("div");
  layer.className = "overlay-layer live-overlay settings-window";
  layer.setAttribute("data-augit-overlay", "");
  layer.innerHTML = dialog(
    "Settings — Augit",
    liveSettingsBody("appearance"),
    // 底栏照权威 `SettingsDialog.createActions()`：OK ＋ Cancel ＋ Apply（主设置对话框
    // `isApplyButtonNeeded = true`、`isResetButtonNeeded = false`，`SettingsDialog.java:86-96,200-215`）
    // ⇒ 「取消 / 应用 / 确定」，与视觉稿同一组。`apply` 只在有未保存修改时可用
    //（`SettingsEditor.updateStatus()`：`editor.getApplyAction().setEnabled(isModified())`）。
    `<button type="button" class="primary-button" data-settings-action="save">OK</button>`
      + `<button type="button" class="secondary-button" data-settings-action="cancel">Cancel</button>`
      + `<button type="button" class="secondary-button" data-settings-action="apply" disabled aria-disabled="true">Apply</button>`
      ,
    true,
    "dialog-xl settings-dialog");
  host.appendChild(layer);
  currentSettingsSession();
  syncSettingsBusy();
  // 复用既有的保存动作绑定（它按 .dialog-xl 结构挂载）。
  bindSettingsSave();
  bindSettingsPages();
  bindSettingsTooltips();
  void ensureGitDetection();
}

/** 读取一次 Git 检测结果（规格 §7.17 的 Git 分类要显示检测结果与最低版本）。 */
async function ensureGitDetection() {
  const live = window.__augitLive;
  if (!live || live.gitDetection !== undefined) return live ? live.gitDetection : null;
  live.gitDetection = null;
  let detection = null;
  try {
    detection = await invoke("git/detect", {}, 15000);
  } catch (error) {
    detection = { available: false, reason: String((error && error.message) || error) };
  }
  live.gitDetection = detection || { available: false, reason: "Cannot read Git detection results." };
  // 对话框正开在 Git 分类上时补一次重绘，避免一直停在"正在检测…"。
  if (live.settingsPage === "git" && document.querySelector(".settings-window")) renderSettingsDialog();
  return live.gitDetection;
}

/** 收集当前分类里已改动的字段到草稿：切页/保存前都必须先调用，否则切页会丢编辑。 */
function collectSettingsDraft() {
  const live = window.__augitLive;
  if (!live) return;
  const draft = live.settingsDraft || (live.settingsDraft = {});
  for (const element of document.querySelectorAll(".settings-page [data-setting]")) {
    const key = element.dataset.setting;
    // 数字字段必须存成数字：宿主的 GetDouble 只接受 JSON number，
    // 存字符串会被静默忽略（字号看起来保存成功、实际没生效）。
    if (element.type === "number") {
      const value = Number(element.value);
      if (Number.isFinite(value)) draft[key] = value;
    } else {
      draft[key] = element.value;
    }
  }
}

/**
 * 设置窗口的导航与字段联动（规格 §7.17）。
 *
 * 文档级委托 + 幂等守卫：设置对话框会被区域刷新整块替换，
 * 挂节点的监听会随节点消失（同 `bindToolRail`/`bindSettingsSave` 的做法）。
 */
function bindSettingsPages() {
  if (window.__augitSettingsPagesBound) return;
  window.__augitSettingsPagesBound = true;

  document.addEventListener('click',event=>{
    const button=event.target.closest?.('[data-settings-nav]');
    const live=window.__augitLive;if(!button||button.disabled||!live)return;
    event.preventDefault();
    const back=button.dataset.settingsNav==='back';
    const from=back?live.settingsBack:live.settingsForward;
    const to=back?live.settingsForward:live.settingsBack;
    if(!from?.length)return;
    to.push(live.settingsPage);switchSettingsPage(from.pop(),{recordHistory:false});
  },true);

  document.addEventListener("click", (event) => {
    const button = event.target.closest?.("[data-restore-reference]");
    const live = window.__augitLive;
    if (!button || !live?.settings) return;
    event.preventDefault();
    const session = currentSettingsSession();
    if (session?.status === 'saving') return;
    collectSettingsDraft();
    Object.assign(live.settingsDraft, REFERENCE_APPEARANCE);
    beginThemePreview();
    applyPageTheme("light");
    renderSettingsDialog();
    syncSettingsDirtyMarkers();
  }, true);

  // 归属判定一律用"在 .settings-layout 里"，不写死外层容器类：
  // 实时外壳是 `.settings-window`，`--scene settings` 是 `.dialog-xl`；
  // 写死容器会让场景里的分类点了不动（实测踩过）。
  document.addEventListener("click", (event) => {
    const row = event.target.closest && event.target.closest("[data-settings-page]");
    if (!row || !row.closest(".settings-layout")) return;
    event.preventDefault();
    switchSettingsPage(row.dataset.settingsPage);
  }, true);

  // 设置搜索（权威 `SettingsFilter` ＋ `SearchableOptionsRegistrar`）：
  //   - 命中判据是**选项**（标签、下拉项、当前取值）与**分类名**，不是只有分类名
  //     （`SearchableOptionsRegistrar.getConfigurables()` 返回 nameHits／contentHits，
  //      `SettingsFilter.shouldBeShowing()` 让"含命中项的分类"保持可见）；
  //   - 文字变化后 **100 ms 去抖**再过滤（`SettingsFilter.update()` 的 `delay(100.milliseconds)`）；
  //   - 一个命中都没有时搜索框底色变红（`SettingsEditor` 把编辑器背景设成 `LightColors.RED`
  //     = `SearchField.errorBackground`，JBColor 兜底 浅 `0xffcccc` / 深 `0x743A3A`）；
  //   - 当前分类没有命中而别的分类有 ⇒ 选中第一个命中的分类（`SettingsFilter.update()` 的
  //     `shouldMoveSelection`），命中项按 spotlight 边框色标出并滚到视野中央
  //     （`SpotlightPainter` 的 `glassPanel.addSpotlight` ＋ `center(component)`）；
  //   - ESC 在文本框有内容时清空过滤（`SettingsSearch.preprocessEventForTextField`）。
  // 过滤**不能**重绘右页以外的状态：重绘由 `switchSettingsPage` 负责，且搜索词记在
  // `live.settingsFilter` 里，重绘后由 `settingsNavHtml` 回填、这里再恢复焦点与光标。
  document.addEventListener("input", (event) => {
    const field = event.target.closest && event.target.closest("[data-settings-filter]");
    if (!field || !field.closest(".settings-layout")) return;
    const live = window.__augitLive;
    if (live) live.settingsFilter = field.value;
    window.clearTimeout(settingsFilterTimer);
    settingsFilterTimer = window.setTimeout(() => refreshSettingsFilter(), 100);
  }, true);
  // ESC 清空搜索：挂在 **window 捕获阶段**，因为"Esc 关弹层"的通用处理者
  //（`bindOverlayEscape`，document 捕获、注册更早）会先跑并整层移除设置对话框；
  // 它只认 `event.defaultPrevented` ⇒ 这里先 `preventDefault()` 就能按权威
  //（`SettingsSearch.preprocessEventForTextField`：文本框有内容时 ESC 清空过滤、事件被消费）
  // 让 ESC 只清搜索、不关对话框；文本为空时仍交给通用处理者关窗。
  window.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    const field = event.target.closest && event.target.closest("[data-settings-filter]");
    if (!field || !field.value) return;
    event.preventDefault();
    const live = window.__augitLive;
    if (live) live.settingsFilter = "";
    field.value = "";
    refreshSettingsFilter();
  }, true);

  // 设置窗口的快捷键与默认动作（都挂在 window 捕获，理由同上：要抢在文档级处理者之前）：
  //   ① `Ctrl+F` = 聚焦并全选搜索框（权威 `SettingsDialog.init()` 把 `SearchTextField.FindAction`
  //      注册到 `ACTION_FIND` 的快捷键上，`SearchTextField.java:490-498`：`selectText()` ＋ `requestFocus()`）；
  //      必须 `stopPropagation`，否则文档级的 `Ctrl+F`（打开"当前文件查找"）也会被触发。
  //   ② 搜索框里的 `↑/↓` = 移动**分类树**的选择（权威 `SettingsSearch.preprocessEventForTextField()`
  //      把无修饰键的上下键委托给 `treeView.getTree().processKeyEvent(event)`，
  //      焦点仍留在搜索框）。
  //   ③ `Enter` = 默认按钮「确定」（权威 `DialogWrapper` 把 OK 动作的按钮 `setDefaultButton`，
  //      单行输入框不消费 Enter；多行输入自己吞掉，所以这里跳过 TEXTAREA）。
  const moveSettingsSelection = (step) => {
    const live = window.__augitLive;
    if (!live) return false;
    const rows = [...document.querySelectorAll(".settings-window .settings-nav [data-settings-page]")]
      .filter((row) => !row.hidden);
    if (rows.length === 0) return false;
    const index = rows.findIndex((row) => row.dataset.settingsPage === live.settingsPage);
    const target = rows[Math.max(0, Math.min(rows.length - 1, (index < 0 ? 0 : index) + step))];
    if (!target || target.dataset.settingsPage === live.settingsPage) return false;
    switchSettingsPage(target.dataset.settingsPage);
    return true;
  };
  window.addEventListener("keydown", (event) => {
    if (event.isComposing || event.keyCode === 229) return;
    if (event.ctrlKey && !event.shiftKey && !event.altKey && !event.metaKey
        && String(event.key).toLowerCase() === "f") {
      const field = document.querySelector(".settings-window [data-settings-filter]")
        || document.querySelector(".dialog-xl [data-settings-filter]");
      if (!field) return;
      event.preventDefault();
      event.stopPropagation();
      field.focus({ preventScroll: true });
      if (typeof field.select === "function") field.select();
      return;
    }
    const searchField = event.target.closest && event.target.closest("[data-settings-filter]");
    if (searchField && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      if (event.shiftKey || event.altKey || event.ctrlKey || event.metaKey) return;
      if (moveSettingsSelection(event.key === "ArrowDown" ? 1 : -1)) event.preventDefault();
      return;
    }
    if (event.key !== "Enter" || event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return;
    const dialog = document.querySelector(".settings-window .dialog");
    if (!dialog || !dialog.contains(event.target)) return;
    // 下拉与多行字段保留原生键盘行为；按钮优先执行自身动作，禁用项不落到 OK。
    if (event.target.matches('select, textarea') || event.target.isContentEditable) return;
    const focused = event.target.closest('button');
    const action = focused || dialog.querySelector('[data-settings-action="save"]');
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.repeat || !action || action.disabled || action.getAttribute('aria-disabled') === 'true') return;
    action.click();
  }, true);

  // Shell 不是"自定义命令"时禁用自定义启动命令输入框：避免"填了却不生效"的错觉。
  document.addEventListener("change", (event) => {
    const select = event.target.closest && event.target.closest('[data-setting="terminalShell"]');
    if (!select || !select.closest(".settings-layout")) return;
    const layout = select.closest(".settings-layout");
    const command = layout.querySelector('[data-setting="terminalCustomCommand"]');
    if (command) command.disabled = select.value !== "Custom";
  }, true);

  // 主题**立即预览**（规格 §7.17 第 3 条）：改选项就当场换色（含设置对话框自身），
  // 但**不写设置** —— 持久化只发生在「应用/确定」（同一小节的状态表：未点击确定前不得持久化）。
  document.addEventListener("change", (event) => {
    const select = event.target.closest && event.target.closest('.settings-layout [data-setting="theme"]');
    if (!select) return;
    beginThemePreview();
    applyPageTheme(previewThemeName(select.value));
  }, true);

  for (const type of ["input", "change"]) {
    document.addEventListener(type, (event) => {
      if (event.target.closest && event.target.closest(".settings-window .settings-page")) syncSettingsDirtyMarkers();
    }, true);
  }
}

/**
 * 设置搜索的取值来源：与 `liveSettingsBody()` 同一套优先级
 * （草稿 > 设置文件 > Git 检测结果），否则搜索会与用户眼前的值不一致。
 */
function settingsSearchValues() {
  const live = window.__augitLive || {};
  return Object.assign({}, live.settings || {}, live.settingsDraft || {}, {
    gitDetection: live.gitDetection || null,
    gitMinimum: live.gitDetection ? live.gitDetection.minimumVersion : "2.40",
  });
}

/**
 * 一个设置字段的可见标签：先按 `label[for]`（元素 id，如 `ui-font-size`）；否则回到 `.form-grid`，
 * 找**承载该字段的那一格**（字段可能包在 `.font-setting` 这类容器里）并取它前面的 `<label>`。
 */
function settingsFieldLabelNode(field, root) {
  if (!field) return null;
  if (field.id) {
    const explicit = (root || document).querySelector(`label[for="${CSS.escape(field.id)}"]`);
    if (explicit) return explicit;
  }
  const grid = field.closest ? field.closest(".form-grid") : null;
  let cell = field;
  if (grid) {
    while (cell && cell.parentElement !== grid) cell = cell.parentElement;
  }
  const parent = (grid && cell) ? grid : field.parentElement;
  if (!parent) return null;
  const children = [...parent.children];
  for (let index = children.indexOf(cell || field) - 1; index >= 0; index -= 1) {
    if (children[index].tagName === "LABEL") return children[index];
  }
  return null;
}

/**
 * 一个分类里可被搜索的文本（权威 `SearchableOptionsRegistrar` 索引的是**选项**：
 * 标签文案、下拉项文案、取值；分类自己的显示名另算 `nameHits`）。
 * 用离屏模板渲染该分类的正文来取，避免维护一份会漂移的标签清单。
 */
function settingsPageSearchTexts(page) {
  const holder = document.createElement("template");
  holder.innerHTML = settingsPageHtml(page, settingsSearchValues(), true);
  const root = holder.content;
  const entries = [...root.querySelectorAll("[data-setting]")].map((field) => {
    const label = settingsFieldLabelNode(field, root);
    const texts = [
      label ? label.textContent : "",
      field.getAttribute("aria-label") || "",
      field.getAttribute("title") || "",
      field.getAttribute("placeholder") || "",
      field.value || "",
      ...[...(field.options || [])].map((option) => option.textContent || ""),
    ];
    return { key: field.dataset.setting, text: texts.join("\u0001") };
  });
  // 只读的固定等宽信息没有 `data-setting` 控件，但仍是可见文本：搜索应能命中该分类。
  for (const node of root.querySelectorAll("[data-settings-search]")) {
    entries.push({ key: "fixed-code", text: node.getAttribute("data-settings-search") || node.textContent || "" });
  }
  return entries;
}

/**
 * 设置搜索的判定与落地（权威 `SettingsFilter` ＋ `SearchableOptionsRegistrar`）。
 * 返回 `{ query, pages }`：`pages` 是命中的分类 id（顺序照导航）。
 */
function applySettingsFilter(layout, rawQuery) {
  const live = window.__augitLive || {};
  const query = String(rawQuery || "").trim().toLowerCase();
  const pages = [];
  const hitsByPage = new Map();
  for (const item of SETTINGS_PAGES) {
    const hits = [];
    if (query && item.title.toLowerCase().includes(query)) pages.push(item.id);
    if (query) {
      for (const entry of settingsPageSearchTexts(item.id)) {
        if (entry.text.toLowerCase().includes(query)) hits.push(entry.key);
      }
    }
    hitsByPage.set(item.id, hits);
    if (query && hits.length > 0 && !pages.includes(item.id)) pages.push(item.id);
  }
  // 导航：命中分类可见（权威 `SettingsFilter.shouldBeShowing()`）；空查询恢复全部。
  for (const row of layout.querySelectorAll(".settings-nav [data-settings-page]")) {
    row.hidden = query.length > 0 && !pages.includes(row.dataset.settingsPage);
  }
  // 无命中 ⇒ 搜索框底色变红（`SearchField.errorBackground`）。
  const noHits = query.length > 0 && pages.length === 0;
  live.settingsFilterNoHits = noHits;
  const field = layout.querySelector("[data-settings-filter]");
  if (field) field.classList.toggle("no-hits", noHits);
  // 命中项标记 + 滚到视野中央（权威 `SpotlightPainter` 的 spotlight 与 `center(component)`）。
  for (const node of layout.querySelectorAll("[data-settings-hit]")) {
    node.removeAttribute("data-settings-hit");
    node.classList.remove("settings-hit");
  }
  const keys = new Set(hitsByPage.get(live.settingsPage) || []);
  let first = null;
  for (const node of layout.querySelectorAll(".settings-page [data-setting]")) {
    if (!keys.has(node.dataset.setting)) continue;
    node.setAttribute("data-settings-hit", "true");
    node.classList.add("settings-hit");
    const label = settingsFieldLabelNode(node, layout);
    if (label) {
      label.setAttribute("data-settings-hit", "true");
      label.classList.add("settings-hit");
    }
    if (!first) first = node;
  }
  if (first && typeof first.scrollIntoView === "function") first.scrollIntoView({ block: "center" });
  return { query, pages };
}

/** 设置搜索的 100 ms 去抖句柄（`live-data.js` 是 module ⇒ 严格模式，未声明的赋值会抛 ReferenceError）。 */
let settingsFilterTimer = 0;

/**
 * 按当前搜索词刷新设置窗口（输入 100 ms 去抖后调用、切页重绘后也会调用）。
 * 当前分类没有命中而别的分类有 ⇒ 切到第一个命中的分类（权威 `SettingsFilter.update()`：
 * 当前 configurable 不在命中集里就移动选择）；切页会重绘，随后这里再跑一次标出命中项。
 */
function refreshSettingsFilter(options = {}) {
  const live = window.__augitLive;
  const layout = document.querySelector(".settings-window .settings-layout")
    || document.querySelector(".dialog-xl .settings-layout")
    || document.querySelector("[data-augit-overlay] .settings-layout");
  if (!live || !layout) return null;
  const result = applySettingsFilter(layout, live.settingsFilter || "");
  if (result.query && result.pages.length > 0 && !result.pages.includes(live.settingsPage)) {
    switchSettingsPage(result.pages[0]);
    return result;
  }
  const field = layout.querySelector("[data-settings-filter]");
  if (field && options.keepFocus !== false) {
    field.focus({ preventScroll: true });
    const end = field.value.length;
    try { field.setSelectionRange(end, end); } catch { /* 非文本输入忽略 */ }
  }
  return result;
}

/**
 * 未保存修改标记与「应用」的可用性（PyCharm 实测的实心圆点 ＋ 权威 `SettingsEditor.updateStatus()`：
 * `getApplyAction().setEnabled(isModified())`）。随输入即时更新，但**不重绘右页** ——
 * 重绘会把焦点与光标位置一起清掉（"输入一个字符就跳到开头"）；只增删导航行上的标记节点、
 * 改底栏按钮的禁用态，因此不需要重建页面。
 */
function syncSettingsDirtyMarkers() {
  const live = window.__augitLive;
  const layout = document.querySelector(".settings-window .settings-layout")
    || document.querySelector("[data-augit-overlay] .settings-layout");
  if (!live || !layout) return;
  collectSettingsDraft();
  const dirty = settingsDirtyPages(live);
  for (const row of layout.querySelectorAll(".settings-nav [data-settings-page]")) {
    const page = row.dataset.settingsPage;
    const existing = row.querySelector(".settings-dirty");
    if (dirty.has(page) && !existing) {
      row.insertAdjacentHTML("beforeend",
        '<span class="settings-dirty" role="status" aria-label="Unsaved changes" title="Unsaved changes"></span>');
    } else if (!dirty.has(page) && existing) {
      existing.remove();
    }
  }
  // 「应用」只在有未保存修改时可用；没有改动时它不解锁（权威同一条 `setEnabled(isModified())`）。
  // 注意按钮在**底栏**、不在 `.settings-layout` 里 ⇒ 必须从对话框（或整页）查。
  const applyButton = document.querySelector(".settings-window [data-settings-action=\"apply\"]")
    || document.querySelector(".dialog-xl [data-settings-action=\"apply\"]")
    || layout.querySelector('[data-settings-action="apply"]');
  if (applyButton) {
    const enabled = dirty.size > 0 && !settingsWritePending;
    applyButton.disabled = !enabled;
    if (enabled) applyButton.removeAttribute("aria-disabled");
    else applyButton.setAttribute("aria-disabled", "true");
  }
  syncSettingsBusy();
}

/** 切到某个分类：先收草稿，再只重绘右页（左导航与底栏保持）。 */
function switchSettingsPage(page,{recordHistory=true}={}) {
  const live = window.__augitLive;
  if (!live) return;
  const allowed = ["appearance", "file-view", "git", "terminal"];
  const next = allowed.includes(page) ? page : "appearance";
  collectSettingsDraft();
  if(recordHistory&&live.settingsPage&&live.settingsPage!==next){
    (live.settingsBack||=[]).push(live.settingsPage);live.settingsForward=[];
  }
  live.settingsPage = next;
  renderSettingsDialog();
  // 搜索驱动的切页：重绘后重新标出命中项并把焦点交回搜索框（权威在过滤期间保持搜索框持有焦点）。
  if (live.settingsFilter) refreshSettingsFilter({ keepFocus: true });
  // 切到 Git 分类时按需取检测结果（场景路径同样要能拿到，否则永远停在"正在检测…"）。
  if (next === "git") void ensureGitDetection();
}

// 原生预热路径在显示前切到请求的分类（齿轮默认 Appearance，终端设置传 Terminal）。
window.__augitSwitchSettingsPage = (page) => switchSettingsPage(page);

/** 用当前分类与草稿重绘设置对话框正文。 */
function renderSettingsDialog() {
  const live = window.__augitLive;
  // 两种承载都要认：实时外壳用 `.settings-window` 覆盖层，
  // `--scene settings` 场景用 `.dialog-xl`（实测只认前者时，场景里点分类不切页）。
  const window_ = document.querySelector(".settings-window .settings-layout")
    || document.querySelector(".dialog-xl .settings-layout")
    || document.querySelector("[data-augit-overlay] .settings-layout");
  if (!live || !window_) return;
  const holder = document.createElement("template");
  holder.innerHTML = liveSettingsBody(live.settingsPage || "appearance");
  const replacement = holder.content.firstElementChild;
  if (!replacement) return;
  window_.replaceWith(replacement);
  bindSettingsPages();
  bindSettingsTooltips();
  syncSettingsDirtyMarkers();
}

/** 独立设置不加载主界面的通用绑定，按钮提示仍使用同一无障碍名称。 */
function bindSettingsTooltips() {
  for (const element of document.querySelectorAll('.settings-window button[aria-label], .settings-window a[aria-label]')) {
    if (!element.title) element.title = element.getAttribute('aria-label');
  }
}

/** 关闭设置对话框。 */
function closeSettingsDialog() {
  settingsSession = null;
  if (window.__augitSettingsSurface) {
    void invoke('window/settings-close', {}, 0).catch(error => { window.__augitError = 'settings-close:' + error.message; });
    return;
  }
  // 取消（含 Esc／右上角关闭）要把预览过的主题退回原设置（规格 §7.17 第 3 条）。
  revertThemePreview();
  document.querySelectorAll(".settings-window").forEach((node) => node.remove());
  restoreDialogFocus();
}

/** 当前**生效**主题：浅色不写 `data-theme`（与视觉稿、外壳 URL 参数的约定一致）。 */
function currentThemeName() {
  return document.body.dataset.theme === "dark" ? "dark" : "light";
}

/** 把主题作用到页面（`design-system.md` §10：只换颜色与资源，不改尺寸、间距与交互状态）。 */
function applyPageTheme(name) {
  if (name === "dark") document.body.dataset.theme = "dark";
  else delete document.body.dataset.theme;
  if (window.__augitSettingsSurface) void invoke('window/settings-preview', {theme:name}).catch(() => {});
  // 终端正文画在 canvas 上，CSS 规则管不到它，主题变化要单独重排一次（与 `theme/changed` 同一条）。
  refreshTerminalTypography();
  if (typeof refreshCommitGraphGeometry === "function") refreshCommitGraphGeometry();
}

/**
 * 设置里选的模式 → 要预览的**生效主题**（规格 §7.17 第 3 条「主题立即预览」）。
 *
 * `System`（跟随 Windows）用浏览器报告的 `prefers-color-scheme` 解析：外壳没有设置过
 * WebView2 的 `PreferredColorScheme`（默认 Auto ⇒ 跟随系统应用模式），而系统应用模式正是
 * 外壳在 `ShellTheme` 里解析生效主题时读的同一个 Windows 设置。
 */
function previewThemeName(mode) {
  const value = String(mode || "").trim().toLowerCase();
  if (value === "dark") return "dark";
  if (value === "light") return "light";
  if (typeof window.matchMedia === "function") {
    const query = window.matchMedia("(prefers-color-scheme: dark)");
    if (query && typeof query.matches === "boolean") return query.matches ? "dark" : "light";
  }
  // 拿不到系统偏好时保持当前生效主题，不擅自改色。
  return currentThemeName();
}

/** 记住预览前的生效主题（只在本次设置会话的第一次预览时记）。 */
function beginThemePreview() {
  const live = window.__augitLive;
  if (!live || live.themePreview) return;
  live.themePreview = { original: currentThemeName() };
}

/** 取消设置：把主题退回预览前（规格 §7.17 第 3 条「取消后恢复原设置」）。 */
function revertThemePreview() {
  const live = window.__augitLive;
  if (!live || !live.themePreview) return;
  const original = live.themePreview.original;
  live.themePreview = null;
  if (currentThemeName() !== original) applyPageTheme(original);
}

/** 应用/确定：预览的主题已成为持久值，不再需要"取消时恢复"的记忆。 */
function commitThemePreview() {
  const live = window.__augitLive;
  if (live) live.themePreview = null;
}


function describeFailure(reason, { unchanged, next }) {
  return [uiMessage(reason || "Operation failed."), unchanged, next].filter(Boolean).join(" ");
}
function resetSettingsSession() { settingsSession = null; }
function setSettingsWritePending(pending) { settingsWritePending = pending; syncSettingsBusy(); }
return { switchSettingsPage, loadSettings, bindSettingsSave, bindSettingsPages, openSettingsDialog, closeSettingsDialog, ensureGitDetection, applyPageTheme, previewThemeName, revertThemePreview, saveSettings, resetSettingsSession, setSettingsWritePending, currentSettingsSession };
}
