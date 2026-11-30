// 外壳注入真实设置时使用；结构与样例版一致，字段值来自设置文件。
function settingsBodyFallback() {
  return settingsLayoutHtml("appearance", null, null);
}

/**
 * 分类 → 该分类的字段（与 `settingsPageHtml` 里的 `data-setting` 一一对应）。
 * 用于"未保存修改"标记；写成常量而不是去 DOM 里反查，是因为标记要在
 * **不重绘右页**的前提下更新（重绘会打断用户正在输入的光标）。
 */
const SETTINGS_PAGE_KEYS = {
  "appearance": ["theme", "textFontFamily", "fontSize"],
  "file-view": ["monospaceFontFamily", "codeFontSize"],
  "git": ["gitExecutablePath"],
  "terminal": ["terminalShell", "terminalCustomCommand"],
};

// 参考外观只写入本次设置草稿；用户点击应用或确定之后才持久化。
const REFERENCE_APPEARANCE = Object.freeze({
  theme: "Light", textFontFamily: "Microsoft YaHei UI", fontSize: 12,
  monospaceFontFamily: "JetBrains Mono", codeFontSize: 13,
});

/**
 * 哪些分类有**未保存的修改**（规格 §7.17 的适配，依据 PyCharm 实测的实心圆点）。
 *
 * 判定口径是"草稿值与该分类的磁盘值不同"，而不是"碰过该分类的字段"：
 * 改回原值后标记应当消失，否则标记会骗人。数值字段按数字比较，
 * 避免 `13`（磁盘）与 `"13"`（输入框字符串）被判成不同。
 */
function settingsDirtyPages(live) {
  const settings = (live && live.settings) || null;
  const draft = (live && live.settingsDraft) || {};
  const dirty = new Set();
  if (!settings) return dirty;
  for (const page of Object.keys(SETTINGS_PAGE_KEYS)) {
    for (const key of SETTINGS_PAGE_KEYS[page]) {
      if (!Object.prototype.hasOwnProperty.call(draft, key)) continue;
      const next = draft[key];
      const current = settings[key];
      const numeric = typeof next === "number" || typeof current === "number";
      // 可选文本的"未设置"可能是 null/undefined，输入框读回是空字符串；两者语义相同，
      // 不能因此把 Terminal 页在用户未改任何值时标成脏（Apply 初始可用 + 蓝点）。
      const text = (value) => value == null ? "" : String(value);
      const same = numeric ? Number(next) === Number(current) : text(next) === text(current);
      if (!same) { dirty.add(page); break; }
    }
  }
  return dirty;
}

/**
 * 设置分类（规格 §7.17）：四个分类各自一个页面，导航点击真正切页。
 * 静态视觉稿与实时外壳**共用同一份结构**，区别只有两点：
 * 取值来源（样例 vs 设置文件）与是否带 `data-setting`（决定能否保存）。
 */
const SETTINGS_PAGES = [
  { id: "appearance", title: "Appearance", depth: 1 },
  { id: "file-view", title: "File View", depth: 1 },
  { id: "git", title: "Git", depth: 0 },
  { id: "terminal", title: "Terminal", depth: 0 },
];

function settingsNavHtml(page, live, dirty) {
  const dirtyPages = dirty || new Set();
  const row = (id, label, depth) => {
    const selected = page === id ? " selected" : "";
    const depthClass = depth > 0 ? ` depth-${depth}` : "";
    const attr = live ? ` data-settings-page="${id}"` : "";
    // 未保存修改标记：复用既有令牌 `--augit-blue`，只加一个点，不新增视觉语言。
    const mark = dirtyPages.has(id)
      ? `<span class="settings-dirty" role="status" aria-label="Unsaved changes" title="Unsaved changes"></span>`
      : "";
    return `<div class="tree-row${depthClass}${selected}"${attr}>${escapeHtml(label)}${mark}</div>`;
  };
  // 搜索框：搜索词与"无命中"态都记在 `live` 上（`live-data.js` 的搜索实现负责写），
  // 因此整块重绘（例如搜索驱动的切页）后这两者都能回填。静态视觉稿没有 live ⇒ 原样输出。
  const filterLive = live ? (window.__augitLive || {}) : {};
  const filterQuery = live ? String(filterLive.settingsFilter || "") : "";
  const noHits = live && filterLive.settingsFilterNoHits ? " no-hits" : "";
  const filter = live ? ` data-settings-filter="true" aria-label="Search settings" value="${escapeHtml(filterQuery)}"` : "";
  return `<nav class="settings-nav">`
    + `<input class="search-field${noHits}" placeholder="Search settings" style="width:100%;margin-bottom:10px"${filter}>`
    + `<div class="settings-nav-tree"><div class="tree-row settings-nav-group">Appearance & Behavior</div>`
    + SETTINGS_PAGES.slice(0, 2).map((item) => row(item.id, item.title, item.depth)).join("")
    + SETTINGS_PAGES.slice(2).map((item) => row(item.id, item.title, item.depth)).join("")
    + `</div></nav>`;
}

/** 单页正文。`live` 为真时带 `data-setting`（可保存），否则是纯展示的视觉稿。 */
function settingsPageHtml(page, values, live) {
  const attr = (key) => (live && key ? ` data-setting="${key}"` : "");
  const value = (key, fallback) => escapeHtml(String(values && values[key] !== undefined && values[key] !== null
    ? values[key] : fallback));
  const themeOption = (option, label) => `<option value="${option}"${values && values.theme === option ? " selected" : ""}>${label}</option>`;
  const shellOption = (option, label) => `<option value="${option}"${values && values.terminalShell === option ? " selected" : ""}>${label}</option>`;


  if (page === "file-view") {
    return `<section class="settings-group"><div class="form-grid">`
      + `<label>Monospaced font</label><div class="font-setting" data-settings-search="Monospaced font JetBrains Mono Size 13"><span data-fixed-code-font>JetBrains Mono</span><label>Size</label><span data-fixed-code-size>13</span></div>`
      + `<label></label><span class="commit-meta">The monospaced font applies to read-only text, Diff, conflicts, and the terminal; Markdown code blocks follow it.</span>`
      + `<label></label><span class="commit-meta">Fonts only affect display; files are not modified.</span>`
      + `</div></section>`;
  }

  if (page === "git") {
    const detection = values && values.gitDetection;
    const state = !detection
      ? "Detecting git.exe…"
      : detection.available
        ? `Detected:${detection.path}${detection.version ? `（${detection.version}）` : ""}`
        : `${detection.reason || "Git not found"}`;
    const tone = detection && !detection.available ? " error" : "";
    return `<section class="settings-group"><div class="form-grid">`
      + `<label for="git-path">git.exe</label><input id="git-path" class="text-field"${attr("gitExecutablePath")} value="${value("gitExecutablePath", "")}" placeholder="Leave empty to search the system PATH">`
      + `<label></label><span class="commit-meta">Git is unavailable without a valid configuration; file browsing remains available.</span>`
      + `<label>Detection result</label><span class="settings-detection${tone}" data-git-detection>${escapeHtml(state)}</span>`
      + `<label>Minimum version</label><span class="commit-meta">Git for Windows ${value("gitMinimum", "2.40")} or newer; older versions disable Git.</span>`
      + `</div></section>`;
  }

  if (page === "terminal") {
    const custom = values && values.terminalShell === "Custom";
    return `<section class="settings-group"><div class="form-grid">`
      + `<label for="terminal-shell">Shell</label><select id="terminal-shell" class="select-field"${attr("terminalShell")}>`
      + shellOption("WindowsPowerShell", "Windows PowerShell") + shellOption("PowerShell7", "PowerShell 7")
      + shellOption("CommandPrompt", "CMD") + shellOption("GitBash", "Git Bash")
      + shellOption("Wsl", "WSL") + shellOption("Custom", "Custom command")
      + `</select><label></label><span class="commit-meta">Invalid configuration reports an error; the shell is not changed silently.</span>`
      + `<label for="terminal-command">Custom startup command</label><input id="terminal-command" class="text-field"${attr("terminalCustomCommand")} value="${value("terminalCustomCommand", "")}" placeholder="For example, wsl.exe -d Ubuntu"${live && !custom ? " disabled" : ""}>`
      + `<label></label><span class="commit-meta">Used when Custom command is selected; an empty command reports an error.</span>`
      + `</div></section>`;
  }

  return `<section class="settings-group"><div class="form-grid">`
    + `<label>Theme</label><select class="select-field"${attr("theme")}>${themeOption("System", "Sync with Windows")}${themeOption("Light", "Light")}${themeOption("Dark", "Dark")}</select>`
    + `<label></label><span class="commit-meta">The theme covers the main UI and previews; fonts only affect display.</span>`
      + `<label>UI font</label><div class="font-setting" data-settings-search="UI font Microsoft YaHei UI Size"><span data-fixed-ui-font title="Microsoft YaHei UI; if unavailable, Segoe UI is used automatically.">${FIXED_UI_FONT_FAMILY}</span><label for="ui-font-size">Size</label><input id="ui-font-size" type="number" min="9" max="40" class="text-field"${attr("fontSize")} value="${value("fontSize", 12)}"></div>`
    + `<label></label><span class="commit-meta">The UI font is fixed to Microsoft YaHei UI (silent Segoe UI fallback); only the size is adjustable. It applies to the tree, tabs, tool windows, menus, buttons, status bar, and Markdown body.</span>`
    + `<label></label><span class="commit-meta">Restore the last workspace and tabs at startup.</span>`
    + `</div><div class="button-row"><button type="button" class="secondary-button" data-restore-reference>Restore Reference Appearance</button></div></section>`;
}

/** 设置窗口的完整正文：左侧分类导航 + 右侧**只显示当前分类**的页面。 */
function settingsLayoutHtml(page, values, live, dirty) {
  const active = SETTINGS_PAGES.some((item) => item.id === page) ? page : "appearance";
  const title = (SETTINGS_PAGES.find((item) => item.id === active) || {}).title || "Appearance";
  return `<div class="settings-layout${live ? " live-settings" : ""}">`
    + settingsNavHtml(active, live, dirty)
    + `<div class="settings-page" data-settings-page-body="${active}">`
    + `<div class="settings-page-header"><nav class="settings-breadcrumbs" aria-label="Settings location">${['appearance','file-view'].includes(active)?'<span>Appearance &amp; Behavior</span><span class="breadcrumb-arrow">'+icon('chevron-right')+'</span>':''}<span>${escapeHtml(title)}</span></nav><div class="settings-navigation"><button type="button" class="icon-button" data-settings-nav="back" aria-label="Back"${!live||!(window.__augitLive?.settingsBack?.length)?' disabled':''}>${icon('arrow-left')}</button><button type="button" class="icon-button" data-settings-nav="forward" aria-label="Forward"${!live||!(window.__augitLive?.settingsForward?.length)?' disabled':''}>${icon('arrow-right')}</button></div></div>`
    + `<div class="settings-content">${settingsPageHtml(active, values, live)}</div>`
    + `</div></div>`;
}

function liveSettingsBody(page) {
  const settings = (window.__augitLive && window.__augitLive.settings) || null;
  if (!settings) return settingsBodyFallback();
  const live = window.__augitLive;
  // 值来源优先级：**未保存草稿** > 设置文件 > Git 检测结果（`git/detect`）。
  // 草稿必须参与渲染，否则切到别的分类再切回来会看到磁盘上的旧值——
  // 用户会以为刚改的内容丢了（规格 §7.17「切页保留未保存编辑」）。
  const values = Object.assign({}, settings, (live && live.settingsDraft) || {}, {
    gitDetection: live ? live.gitDetection || null : null,
    gitMinimum: live && live.gitDetection ? live.gitDetection.minimumVersion : "2.40",
  });
  return settingsLayoutHtml(page || (live && live.settingsPage) || "appearance", values, true, settingsDirtyPages(live));
}
