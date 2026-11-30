// 界面字体固定为 Microsoft YaHei UI；只在系统缺字时由字体栈静默回退。
const FIXED_UI_FONT_FAMILY = "Microsoft YaHei UI";
const FIXED_UI_FONT_STACK = '"Microsoft YaHei UI", "Segoe UI", "Microsoft YaHei", sans-serif';

// 字体设置只改变显示：界面字号与正文等宽字号/字族相互独立（规格 §7.14 与设置页）。
// 预览参数（ui-size / code-size）优先于真实设置，便于视觉稿做字号对照。
function typographyFamily(name, fallback) {
  const cleaned = String(name ?? "").replace(/["\'\\;{}()]/g, "").replace(/\s+/g, " ").trim();
  return cleaned.length > 0 ? `"${cleaned}", ${fallback}` : null;
}



// 规格 §154：调整界面字号时保持"原文档控件、树选择和首个可见节点、正文选择与滚动位置"。
// 行高由界面字号推导（`--augit-tree-height` 等），而 `scrollTop` 是像素值：
// 只改字号不回填，列表会停到别的节点上 —— 实测（tools/audit/live-shell.spec.cjs）
// 行高 28px→34px、`scrollTop` 仍为 260 时，树的首个可见行从 `docs/bulk-006.txt`
// 变成了 `docs/bulk-004.txt`。这里在改字号前记录每个可滚动容器中首个可见子节点的
// 视口偏移，改完后按**同一节点**回填，而不是按比例缩放像素。
function captureScrollAnchors() {
  const anchors = [];
  for (const node of document.querySelectorAll(".augit-window *")) {
    if (node.clientHeight <= 0 || node.scrollHeight <= node.clientHeight + 1) continue;
    const box = node.getBoundingClientRect();
    const first = [...node.children].find((child) => child.getBoundingClientRect().bottom > box.top + 1) || null;
    anchors.push({ node, first, offset: first ? first.getBoundingClientRect().top - box.top : 0, scrollTop: node.scrollTop });
  }
  return anchors;
}

function restoreScrollAnchors(anchors) {
  for (const anchor of anchors) {
    if (!anchor.node.isConnected) continue;
    // 锚点节点消失（列表被替换）时退回保存的像素位置，至少不引入额外跳动。
    if (!anchor.first || !anchor.first.isConnected) {
      if (Math.abs(anchor.node.scrollTop - anchor.scrollTop) > 0.5) anchor.node.scrollTop = anchor.scrollTop;
      continue;
    }
    const box = anchor.node.getBoundingClientRect();
    const delta = (anchor.first.getBoundingClientRect().top - box.top) - anchor.offset;
    if (Math.abs(delta) > 0.5) anchor.node.scrollTop += delta;
  }
}

let typographyGeneration = 0;
async function applyTypography({ uiSize = null, codeSize = null, uiFamily = null, monospaceFamily = null } = {}) {
  const generation = ++typographyGeneration;
  const scrollAnchors = captureScrollAnchors();
  const root = document.documentElement.style;
  // 界面字体族不再接受用户/设置值；仅视觉稿的 ui-family 预览参数可覆盖字体族。
  const font = uiFamily ? typographyFamily(uiFamily, FIXED_UI_FONT_STACK) : FIXED_UI_FONT_STACK;
  root.setProperty("--augit-font", font || FIXED_UI_FONT_STACK);
  const code = typographyFamily(monospaceFamily, '"Cascadia Mono", Consolas, "Courier New", monospace');
  if (code) root.setProperty("--augit-code", code);

  const size = Number(uiSize);
  if (Number.isFinite(size) && size >= 9 && size <= 40) root.fontSize = `${size}px`;
  const codePixels = Number(codeSize);
  if (Number.isFinite(codePixels) && codePixels >= 9 && codePixels <= 40) {
    root.setProperty("--augit-code-size", `${codePixels}px`);
  }

  const codeStyle = getComputedStyle(document.documentElement);
  const effectiveCodeSize = parseFloat(codeStyle.getPropertyValue('--augit-code-size')) || 13;
  const effectiveCodeFamily = codeStyle.getPropertyValue('--augit-code');
  // 损坏或缺失的字体资源走既有回退链，不能阻止整页完成布局。
  await document.fonts.load(`${effectiveCodeSize}px ${effectiveCodeFamily}`, 'Ag 0123456789').catch(() => []);
  await document.fonts.ready;
  // 初始化、预览和设置应用可能并发；旧字体的迟到结果不能覆盖最新行高和滚动锚点。
  if (generation !== typographyGeneration) return;
  // 静态终端与实时网格使用相同的参考字体基础高度。
  const terminalFontLoaded = [...document.fonts].some(face => face.family.replaceAll(String.fromCharCode(34), '') === 'JetBrains Mono' && face.style === 'normal' && face.weight === '400' && face.status === 'loaded');
  const terminalFirstFont = effectiveCodeFamily.split(',')[0].trim().replaceAll(String.fromCharCode(34), '');
  root.setProperty('--terminal-line-height', terminalFirstFont === 'JetBrains Mono' && terminalFontLoaded ? String(Math.ceil(effectiveCodeSize * 1.02) + Math.ceil(effectiveCodeSize * .3)) + 'px' : 'normal');
  // 字体加载完成后才测量正文，避免首次布局使用回退字体的字宽和行高。
  root.setProperty('--code-line-height', `${codeLineHeight(effectiveCodeFamily, effectiveCodeSize)}px`);
  const context = document.createElement("canvas").getContext("2d");
  const family = getComputedStyle(document.documentElement).fontFamily;
  const uiPixels = Number.parseFloat(getComputedStyle(document.documentElement).fontSize) || 12;
  // 用户字号缩放先按 0.25 档量化，再应用各组件自己的尺寸；不能把字形框加固定留白
  // 当作 Tree/List 的行高补丁（JBUIScale.discreteScale、LafManagerImpl.patchRowHeight）。
  const uiScale = Math.max(0.75, Math.round(uiPixels / 12 * 4) / 4);
  root.setProperty("--augit-ui-scale", uiScale);
  let height = 0;
  for (const role of ["normal", "600", "italic"]) {
    context.font = `${role} ${uiPixels}px ${family}`;
    const metrics = context.measureText("国Ag");
    height = Math.max(height, Math.ceil(metrics.fontBoundingBoxAscent + metrics.fontBoundingBoxDescent));
  }
  const length = (name, pixels) => root.setProperty(`--augit-${name}`, `${pixels}px`);
  for (const [name, base] of [['icon-size',16], ['compact-icon-size',13], ['rail-icon-size',20], ['icon-hit',28], ['mode-hit',26], ['rail-width',37], ['rail-step',40], ['rail-inset',5], ['rail-right-inset',2], ['rail-radius',6]]) {
    length(name, Math.round(base * uiScale));
  }
  // 复选框画布、外接绘制区和描边分别度量，不能把15px中心路径当作外框。
  for (const [name, base] of [['check-canvas',24], ['check-visible',16], ['check-focus',18], ['check-selected-focus',22], ['check-stroke',1], ['change-inset',12]]) {
    length(name, name === 'check-stroke' ? base * uiScale : Math.round(base * uiScale));
  }
  length("title-height", Math.max(Math.round(44 * uiScale), height + 18));
  length("title-text-height", Math.max(30, height + 4));
  // IntelliJ TabbedPane.tabHeight=40 是默认下限；EditorTabs 上下 insets 各 6px，
  // 放大字号时容器按字高加 12px，保持标签正文两侧留白对称。
  length("tab-height", Math.max(Math.round(40 * uiScale), height + Math.round(12 * uiScale)));
  length("project-header-height", Math.max(Math.round(39 * uiScale), height + 10));
  // 文件树行高按24px基准离散缩放，并以实际字形高度保底。
  length("tree-height", Math.max(Math.round(24 * uiScale), height));
  // ClassicPainter左缩进不小于16px展开图标画布的一半，整数除法再加右缩进。
  // 默认为max(7,16/2)+11=19；只相加7+11会比参考少一个逻辑像素。
  length("tree-indent", Math.max(Math.round(7 * uiScale), Math.floor(Math.round(16 * uiScale) / 2)) + Math.round(11 * uiScale));
  length("tree-inset", Math.round(4 * uiScale));
  length("tree-control", Math.round(8 * uiScale));
  length("tree-control-gap", Math.round(4 * uiScale));
  length("tree-icon-slot", Math.max(16, Math.round(16 * uiScale)));
  length("history-date-width", Math.round(504 * uiScale));
  length("history-date-field-height", Math.max(28, height + 8));
  length("history-date-title-height", Math.max(34, height + 10));
  length("document-toolbar-height", Math.max(Math.round(36 * uiScale), height + 8));
  length("diff-toolbar-height", Math.max(Math.round(39 * uiScale), height + 12));
  length("diff-filebar-height", Math.max(31, height + 12));
  length("diff-unified-row-height", Math.max(24, height + 4));
  length("diff-unified-filebar-height", Math.max(55, Math.max(24, height + 4) * 2 + 7));
  // 状态栏的 New UI Widget.border 垂直 insets 共 12px；默认高度 28，大字号时随文本高度扩展。
  // 参考默认状态栏为 28px；Chromium 的字体包围盒不包含 AWT leading，
  // 因此保留实测基准下限，再按组件字号档位与实际字形扩展。
  const statusHeight = Math.max(Math.round(28 * uiScale), height + Math.round(12 * uiScale));
  length("status-height", statusHeight);
  // 终端打开时参考状态栏比普通页面高约 7 物理px（4 CSS）；保留基准供终端态叠加。
  length("status-height-base", statusHeight);
  length("find-height", Math.max(42, height + 16, Math.round(28 * uiScale) + 14));
  length("find-edit-height", Math.max(30, height + 4, Math.round(28 * uiScale) + 2));
  length("history-header-height", Math.max(38, height + 14));
  length("history-tab-height", Math.max(24, height + 4));
  length("history-filter-height", Math.max(36, height + 14));
  length("history-input-height", Math.max(25, height + 2));
  length("history-row-height", Math.max(Math.round(26 * uiScale), height + Math.round(2 * uiScale)));
  // 文件历史列表表头：权威的表头高度默认 25（`TableHeader.height`，DarculaTableHeaderUI.java:115），
  // 字号变大时按文本高同步增长，避免表头文字被固定高度裁切。
  length("history-columns-height", Math.max(25, height + 6));
  length("history-file-row-height", Math.max(Math.round(24 * uiScale), height));
  length("history-toolbar-height", Math.max(39, height + 12));
  length("history-detail-title-height", Math.max(40, height * 2));
  length("history-detail-meta-height", Math.max(20, height));
  const bottomMinimum = Math.max(180, height * 4 + 80);
  length("bottom-min-height", bottomMinimum);
  // 实时界面的底部面板高度由保存值或拖拽决定，只有预览才用推导值（否则会覆盖用户尺寸）。
  const settings = window.__augitLive && window.__augitLive.settings;
  const savedBottom = settings ? Number(settings.bottomPanelHeight) : Number.NaN;
  if (!(Number.isFinite(savedBottom) && savedBottom > 0)) {
    root.setProperty("--augit-bottom-height", `clamp(${bottomMinimum}px, 31vh, ${Math.max(305, bottomMinimum)}px)`);
  }
  // 字号改变后重新把保存尺寸映射到当前视口；不覆盖磁盘中的首选尺寸。
  if (typeof window.__augitApplyPanelSizes === 'function') window.__augitApplyPanelSizes(settings || {});
  // 提交图的几何按**实际行高**重算：权威 `PaintParameters.scaleWithRowHeight` 让节点半径、轨距、
  // 线宽与图形文字间距都跟着行高走（design-system.md §8.3.2）。行高本身由上面的
  // `history-row-height` 写入 `:root`，因此这里只需按新行高重绘一次。
  window.__augitMeasureWorkbench?.();
  restoreScrollAnchors(scrollAnchors);
  document.body.dataset.typographyPreview = "ready";
}

async function applyTypographyPreview() {
  const query = new URLSearchParams(window.location.search);
  const previewSize = (name) => {
    const raw = query.get(name);
    if (raw === null) return null;
    const value = Number(raw);
    return Number.isFinite(value) && value >= 9 && value <= 40 ? value : null;
  };
  // 字体族也可以按对照需要临时覆盖：实时外壳用用户保存的字体，视觉稿用设计基线字体，
  // 逐页对照必须先把两侧字体与字号设成相同（规格 §5.4），否则量到的几何差异全是字体造成的。
  const previewFamily = (name) => {
    const raw = query.get(name);
    if (raw === null) return null;
    const cleaned = raw.replace(/["'\\;{}()]/g, "").replace(/\s+/g, " ").trim();
    return cleaned.length > 0 && cleaned.length <= 60 ? cleaned : null;
  };
  const settings = window.__augitLive && window.__augitLive.settings ? window.__augitLive.settings : null;
  await applyTypography({
    uiSize: previewSize("ui-size") ?? (settings ? settings.fontSize : null),
    codeSize: previewSize("code-size") ?? (settings ? settings.codeFontSize : null),
    uiFamily: previewFamily("ui-family"),
    monospaceFamily: previewFamily("code-family") ?? (settings ? settings.monospaceFontFamily : null),
  });
}

const trayArrowShape = '<g fill="currentColor" stroke="none"><path d="M4.64645 5.14645C4.45118 5.34171 4.45118 5.65829 4.64645 5.85355L7.64645 8.85355C7.84171 9.04882 8.15829 9.04882 8.35355 8.85355L11.3536 5.85355C11.5488 5.65829 11.5488 5.34171 11.3536 5.14645C11.1583 4.95118 10.8417 4.95118 10.6464 5.14645L8.5 7.29289V1.5C8.5 1.22386 8.27614 1 8 1C7.72386 1 7.5 1.22386 7.5 1.5V7.29289L5.35355 5.14645C5.15829 4.95118 4.84171 4.95118 4.64645 5.14645Z"/><path fill-rule="evenodd" clip-rule="evenodd" d="M4.77639 8.55279L5.5 10H10.5L11.2236 8.55279C11.393 8.214 11.7393 8 12.118 8H14C14.5523 8 15 8.44772 15 9V13C15 13.5523 14.5523 14 14 14H2C1.44772 14 1 13.5523 1 13V9C1 8.44772 1.44772 8 2 8H3.88197C4.26074 8 4.607 8.214 4.77639 8.55279ZM3.88197 9L4.88197 11H11.118L12.118 9H14V13H2V9H3.88197Z"/></g>';

const toolbarIconShapes = {
  // 菜单（汉堡）：权威 expui/general/menu.svg 是 3 条实心条，中线 y=3.5/7.5/11.5、x2..14（平头）。
  "menu": '<path stroke-linecap="butt" d="M2 3.5h12M2 7.5h12M2 11.5h12"/>',
  "window-minimize": '<rect x="3" y="8" width="10" height="1" fill="currentColor" stroke="none"/>',
  "window-maximize": '<rect x="3.5" y="3.5" width="9" height="9" fill="none"/>',
  "window-restore": '<g fill="currentColor" stroke="none"><path fill-rule="evenodd" d="M5 3H13V11H5ZM6 4V10H12V4Z"/><path fill-rule="evenodd" d="M3 5H11V13H3ZM4 6V12H10V6Z"/></g>',
  "window-close": '<g fill="currentColor" stroke="none"><rect x="1.5" y="7.5" width="13" height="1" transform="rotate(45 8 8)"/><rect x="1.5" y="7.5" width="13" height="1" transform="rotate(-45 8 8)"/></g>',
  // 工具窗口项目图标复用 expui/toolwindows/project.svg 的折角与圆角路径。
  "folder": '<path d="M8.15132 4.35836 8.29689 4.5H8.5h4.5c.8284 0 1.5.67157 1.5 1.5v6.1333c0 .7857-.5896 1.3667-1.25 1.3667H2.75c-.66045 0-1.25-.581-1.25-1.3667V3.86667C1.5 3.08099 2.08955 2.5 2.75 2.5h3.28823c.13024 0 .25534.05082.34868.14164z"/>',
  "git-commit-horizontal": '<g fill="currentColor" stroke="none"><path fill-rule="evenodd" d="M8 5a3 3 0 1 0 0 6 3 3 0 0 0 0-6ZM8 6a2 2 0 1 1 0 4 2 2 0 0 1 0-4Z"/><rect x="0" y="7.5" width="5.5" height="1" rx="0.5"/><rect x="10.5" y="7.5" width="5.5" height="1" rx="0.5"/></g>',
  "git-branch": '<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M12.1232 2.67714C11.7828 2.33692 11.3696 2.16676 10.8834 2.16676C10.3975 2.16676 9.98427 2.33682 9.64395 2.67714C9.30375 3.01737 9.13366 3.43051 9.13366 3.91672C9.13366 4.23268 9.21242 4.52588 9.37041 4.79626C9.52838 5.06666 9.74087 5.27787 10.0084 5.42971C10.0084 5.74567 9.98273 6.02377 9.93118 6.26375C9.87939 6.50373 9.79441 6.71478 9.67597 6.8972C9.55721 7.07953 9.43442 7.23436 9.30672 7.36203C9.17899 7.4897 8.99973 7.60961 8.76885 7.72208C8.538 7.83449 8.32366 7.92857 8.12624 8.00464C7.92881 8.08047 7.66288 8.17008 7.32869 8.27342C6.72097 8.46187 6.25317 8.63491 5.92501 8.793V4.26292C6.19238 4.11111 6.40507 3.89993 6.56303 3.62953C6.72097 3.35912 6.79995 3.06589 6.79995 2.74993C6.79995 2.26388 6.62988 1.85064 6.28956 1.51042C5.94937 1.17022 5.53623 1 5.05005 1C4.56383 1 4.15069 1.1701 3.81037 1.51042C3.47018 1.85064 3.29999 2.26388 3.29999 2.74993C3.29999 3.06589 3.37897 3.35912 3.5369 3.62953C3.69487 3.89993 3.90752 4.11111 4.17492 4.26292V11.7371C3.90752 11.8888 3.69487 12.1002 3.5369 12.3705C3.37897 12.641 3.29999 12.9343 3.29999 13.2501C3.29999 13.7362 3.47005 14.1494 3.81037 14.4896C4.15069 14.8298 4.56393 15 5.05005 15C5.53614 15 5.94937 14.8298 6.28956 14.4896C6.62979 14.1494 6.79995 13.7362 6.79995 13.2501C6.79995 12.9343 6.72097 12.641 6.56303 12.3705C6.40504 12.1002 6.19238 11.8888 5.92501 11.7371V11.5001C5.92501 11.0809 6.05109 10.7772 6.30323 10.5888C6.55537 10.4003 7.07035 10.1846 7.84823 9.94163C8.66867 9.68029 9.28553 9.43405 9.6987 9.20307C11.0598 8.43155 11.7464 7.17367 11.7585 5.42968C12.0261 5.27787 12.2386 5.06663 12.3965 4.79622C12.5544 4.52582 12.6335 4.23265 12.6335 3.91669C12.6336 3.4306 12.4634 3.01746 12.1232 2.67714Z"/>',
  "search": '<circle cx="7" cy="7" r="4.5"/><path d="M10.1992 10.2002 13.4992 13.4961"/>',
  // expui/inline/searchHistory.svg：空心环、斜向手柄和右上小三角。
  "history-search": '<g fill="currentColor" stroke="none"><path d="M8.85355 10.1432c-.19526-.19531-.51184-.19531-.7071 0-.19527.1953-.19527.5118 0 .7071l2.99925 2.9992c.1952.1953.5118.1953.7071 0 .1952-.1952.1952-.5118 0-.7071zM9 7c0 2.20914-1.79086 4-4 4v1c2.76142 0 5-2.23858 5-5zm-4 4c-2.20914 0-4-1.79086-4-4H0c0 2.76142 2.23858 5 5 5zm-4-4c0-2.20914 1.79086-4 4-4V2C2.23858 2 0 4.23858 0 7zm4-4c2.20914 0 4 1.79086 4 4h1c0-2.76142-2.23858-5-5-5z"/><path d="M11 7l2.5 2.5L16 7z"/></g>',
  "history-back": '<path d="m12 2-6 6 6 6"/>',
  "arrow-up": '<path d="M8 14V3.9M3.65 6.35 8 2l4.35 4.35"/>',
  "arrow-down": '<path d="M8 2v10.1M3.65 9.65 8 14l4.35-4.35"/>',
  "arrow-left": '<path d="M14 8H3.9M6.35 3.65 2 8l4.35 4.35"/>',
  "arrow-right": '<path d="M2 8h10.1M9.65 3.65 14 8l-4.35 4.35"/>',
  "chevron-left": '<path d="m10 4.5-3.5 3.5 3.5 3.5"/>',
  "chevron-right": '<path d="m6 4.5 3.5 3.5-3.5 3.5"/>',
  "chevron-up": '<path d="m4.5 9.75 3.5-3.5 3.5 3.5"/>',
  "plus": '<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M7 1H8V7H14V8H8V14H7V8H1V7H7Z"/>',
  "minus": '<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M1 7H14V8H1Z"/>',
  // 删除：权威 expui/general/delete.svg —— 盖 x2..14、桶体 x4..12（底角圆角）、把手为弧形，
  // 且桶内**有两条竖线**（x6.5／x9.5，y7..12，这是 trash-2 与普通垃圾桶的区别）。
  "trash-2": '<path d="M2.5 4.5h11"/><path d="M6.5 4.5V3.3a1 1 0 0 1 1-1h1a1 1 0 0 1 1 1v1.2"/><path d="M4.5 6.5h7v6a1 1 0 0 1-1 1h-5a1 1 0 0 1-1-1z"/><path d="M6.5 8v3.5M9.5 8v3.5"/>',
  "x": '<path stroke-width="1" d="m3.5 12.5 9-9m0 9-9-9"/>',
  // 标签关闭：权威 expui/general/closeSmall.svg 是填充叉、可见约 7 单位、固定色 #A8ADBD。
  // 与对话框/搜索用的 16px `x` 描边叉分开登记，避免改一处影响通用关闭动作。
  "close-small": '<path fill="currentColor" stroke="none" fill-rule="evenodd" clip-rule="evenodd" d="M11.4939 4.48784C11.3002 4.28007 10.9724 4.27548 10.7729 4.47775L8.00074 7.28849L5.22871 4.47788C5.02922 4.27561 4.70143 4.2802 4.50768 4.48797C4.32506 4.68382 4.32933 4.98882 4.51736 5.17947L7.29908 7.99991L4.51756 10.8201C4.32953 11.0108 4.32526 11.3158 4.50788 11.5116C4.70163 11.7194 5.02942 11.724 5.22892 11.5217L8.00074 8.71133L10.7727 11.5219C10.9722 11.7241 11.3 11.7196 11.4937 11.5118C11.6764 11.3159 11.6721 11.0109 11.484 10.8203L8.7024 7.99991L11.4843 5.17934C11.6723 4.98869 11.6766 4.68368 11.4939 4.48784Z"/>',
  "pilcrow": '<g stroke-width="1"><ellipse cx="6" cy="5" rx="4" ry="4"/><path d="M8 1v14M12 1v14"/></g>',
  "corner-down-right": '<path stroke-width="1" d="M2 2v9h11M9 7l4 4-4 4"/>',
  "history-expand": '<path d="M8 1v14M4 5l4-4 4 4M4 11l4 4 4-4"/>',
  "cloud": '<path d="m3 8 5-4 5 4-5 4Z"/><circle cx="3" cy="8" r="2.2"/><circle cx="8" cy="4" r="2.2"/><circle cx="13" cy="8" r="2.2"/><circle cx="8" cy="12" r="2.2"/>',
  "stash": trayArrowShape,
  "folder-git-2": '<g stroke-width="1"><path d="M.5 4h5l2-2h8v12H.5Z M7.5 8h4v2"/><circle cx="7" cy="7.5" r="1.5"/><circle cx="12" cy="7.5" r="1.5"/><circle cx="12" cy="11.5" r="1.5"/></g>',
  // 分支菜单的更新项目与推送按 `expui/vcs/update.svg`、`expui/vcs/push.svg` 校准：
  // 两者互为 180° 旋转，更新项目朝左下、推送朝右上。其余分支菜单图标尚未计为校准完成。
  "branch-update": '<path d="m12 4-8 8H8M4 12V8"/>',
  "branch-push": '<path d="m4 12 8-8H8M12 4v4"/>',
  // 区分大小写：权威 expui/inline/matchCase.svg 是**填充的 "Cc" 字形对**（字体轮廓）。
  // 按 §7.0 不复制字体轮廓，这里按官方渲染比例自绘等效版本：大 C（中心 5.2,7.4、半径 4.6）
  // + 右下小 c（中心 11.7,11.3、半径 3.0），开口都朝右。
  "case-sensitive": '<path d="M8.16 3.88A4.6 4.6 0 1 0 8.16 10.92"/><path d="M13.63 9A3 3 0 1 0 13.63 13.6"/>',
  // 查找面板「全字匹配」：权威 expui/inline/exactWords.svg 是**填充的字母 W**（描边宽约 1.33px），
  // 不是旧版的 |ab| 括号形。这里按官方 W 的中心线自绘描边等效版本（官方外缘 x1.30..14.51、y3.9..13）。
  "whole-word": '<path d="M2.1 4.6 5 12.6 7.9 5.5 10.8 12.6 13.7 4.6"/>',
  // 查找面板「正则」：权威 expui/inline/regex.svg 的星号与**实心方点**（x2.9675 y12.35 1.65×1.65），
  // 不是圆点。星号保持现有的描边三线形式（与官方填充字形渲染等效）。
  "regex": '<g stroke-width="1"><path d="M10.5 3v7m-3-5.25 6 3.5m-6 0 6-3.5"/><rect x="2.9675" y="12.35" width="1.65" height="1.65" fill="currentColor" stroke="none"/></g>',
  // 齿轮按官方 expui/general/settings.svg 的外缘实测参数自绘：瓣尖是绕中心 r=6.5 的圆弧（跨瓣尖中心 ±9.1°）、
  // 瓣谷是 r=1.073 的凹弧（中心在谷射线 6.013 处）、瓣侧是连接两者的直线（中心线到中心垂距 4.186 / 法线 −29°）。
  // 中心孔为 r=2.151 的 1px 环（外 2.651 / 内 1.651）。逐角外缘偏差 ≤0.04px。
  "settings": '<path d="M14.072 5.681A6.5 6.5 0 0 0 13.044 3.901L10.988 3.865A1.073 1.073 0 0 1 10.087 3.345L9.028 1.582A6.5 6.5 0 0 0 6.972 1.582L5.913 3.345A1.073 1.073 0 0 1 5.012 3.865L2.956 3.901A6.5 6.5 0 0 0 1.928 5.681L2.925 7.48A1.073 1.073 0 0 1 2.925 8.52L1.928 10.319A6.5 6.5 0 0 0 2.956 12.099L5.012 12.135A1.073 1.073 0 0 1 5.913 12.655L6.972 14.418A6.5 6.5 0 0 0 9.028 14.418L10.087 12.655A1.073 1.073 0 0 1 10.988 12.135L13.044 12.099A6.5 6.5 0 0 0 14.072 10.319L13.075 8.52A1.073 1.073 0 0 1 13.075 7.48L14.072 5.681Z"/><circle cx="8" cy="8" r="2.151"/>',
  "document-source": '<path stroke-width="1" d="M3 3.5h10M3 6.5h10M3 9.5h10M3 12.5h10"/>',
  "document-split": '<g stroke-width="1"><path d="M1.5 3.5H6M1.5 6.5H6M1.5 9.5H6M1.5 12.5H6"/><rect x="8.5" y="2.5" width="6" height="11" rx="1.5"/></g>',
  // 预览模式：权威 expui/general/previewOnly.svg = 圆角框（rx1.5）+ 圆点(10,6) r1.5 + 山形（x2.36→12.0）。
  "document-preview": '<g stroke-width="1"><rect x="2.5" y="2.5" width="11" height="11" rx="1.5"/><circle cx="10" cy="6" r="1.5"/><path d="M2.36 9.5 4.18 7.67 12 13.5"/></g>',
  "document-formatted": '<g fill="none" stroke-width="1"><path d="M6.5 2.5C4.5 2.5 4.5 4.5 4.5 6c0 1.2-1 1.2-1 2s1 0.8 1 2c0 1.5 0 3.5 2 3.5M9.5 2.5c2 0 2 2 2 3.5 0 1.2 1 1.2 1 2s-1 .8-1 2c0 1.5 0 3.5-2 3.5"/></g>',
  // 缩小：同圆，只有减号（横条 y=8 跨 x4..12）。
  "zoom-out": '<circle cx="8" cy="8" r="6.5"/><rect x="4" y="7.5" width="8" height="1" rx="0.5" fill="currentColor" stroke="none"/>',
  // 放大：权威 expui/image/zoomIn.svg = **无手柄的圆**（中心 8,8、r6.5）+ 贯穿圆心的加号
  // （竖条 x=8 跨 y4..12、横条 y=8 跨 x4..12，官方是 rx0.5 的实心条，这里用圆头 1px 线等效）。
  "zoom-in": '<circle cx="8" cy="8" r="6.5"/><g fill="currentColor" stroke="none"><rect x="7.5" y="4" width="1" height="8" rx="0.5"/><rect class="image-zoom-crossbar" x="12" y="7.5" width="1" height="8" rx="0.5" transform="rotate(90 12 7.5)"/></g>',
  // 适应区域：权威 expui/image/fitContent.svg = 圆角外框（1.5,2.5 13×11 rx1.5）+ 两组内角线
  // （左上：竖 x4.5 跨 y5..9、横 y5.5 跨 x4..8；右下：竖 x11.5 跨 y7..11、横 y10.5 跨 x8..12）。
  "image-fit": '<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><g fill="currentColor" stroke="none"><rect x="11" y="7" width="1" height="4" rx="0.5"/><rect x="12" y="10" width="1" height="4" rx="0.5" transform="rotate(90 12 10)"/><rect x="4" y="5" width="1" height="4" rx="0.5"/><rect x="8" y="5" width="1" height="4" rx="0.5" transform="rotate(90 8 5)"/></g>',
  // 单栏：权威 expui/diff/unified.svg —— 外缘 2..14、外圆角 2／内圆角 1 ⇒ 中心线圆角 1.5。
  "diff-unified": '<rect stroke-width="1" x="2.5" y="2.5" width="11" height="11" rx="1.5"/>',
  // 双栏：同一外框（中心线圆角 1.5）+ 中缝。官方两栏内缘在 y3..13，故中缝取 `M8 3v10`，
  // 而不是画到外框中心线（2.5..13.5）——那样会穿过上下边线。
  "diff-side-by-side": '<g stroke-width="1"><rect x="2.5" y="2.5" width="11" height="11" rx="1.5"/><path d="M8 3v10"/></g>',
  "diff-ignore-whitespace": '<path stroke-width="1" d="M9 2.5v11M12 2.5v11M14 2.5H6a3.5 3.5 0 0 0 0 7h3"/>',
  "ellipsis-vertical": '<g fill="currentColor" stroke="none"><circle cx="8" cy="3" r="1"/><circle cx="8" cy="8" r="1"/><circle cx="8" cy="13" r="1"/></g>',

  // expui/general/copy.svg：前页为 9×10、1.5 圆角，后页保留完整右侧轮廓与三条横线。
  "copy": '<rect x="2.5" y="3.5" width="9" height="10" rx="1.5" stroke="currentColor" stroke-width="1"/><g fill="currentColor" stroke="none"><rect x="5" y="6" width="4" height="1" rx="0.5"/><rect x="5" y="8" width="4" height="1" rx="0.5"/><rect x="5" y="10" width="4" height="1" rx="0.5"/><path fill-rule="evenodd" clip-rule="evenodd" d="M11.0017 2H11.5998C12.373 2 12.9998 2.6268 12.9998 3.4V3.91081C13.0011 3.94038 13.0017 3.97011 13.0017 4V11.5482C13.6063 11.1124 13.9998 10.4021 13.9998 9.6V3.4C13.9998 2.07452 12.9253 1 11.5998 1H6.39978C5.59677 1 4.88587 1.39437 4.4502 2H6.39978H11.0017Z"/></g>',
  "cherry": '<circle cx="3.5" cy="11.5" r="2.5"/><circle cx="11.5" cy="12.5" r="2.5"/><path d="M3.5 9C4 6 10 6 10 2 M11.5 10C13 6 10 5 10 2 M10 2C7 2 6 3 6 5"/>',
  "git-branch-plus": '<circle cx="4" cy="3" r="2"/><circle cx="4" cy="13" r="2"/><circle cx="12" cy="3" r="2"/><path d="M4 5v6M4 10C4 6 12 9 12 5M12 9v6M9 12h6"/>',
  "tag": '<path d="M1 3h7l7 7-6 5-8-7Z"/><circle cx="4.5" cy="6.5" r="1"/>',
  // 收藏：权威 `platform/icons/src/nodes/favorite.svg` 是五角星多边形（固定填充 #F4AF3D）。
  // Augit 的图标一律跟随 currentColor（这样禁用/深色/浅色都能正确着色），故同形但用 currentColor 填充；
  // 色值差异登记在轮次记录里。
  "star": '<polygon fill="currentColor" stroke="none" points="8 11.5 3.7 14.3 5 9.3 1 6.1 6.1 5.8 8 1 9.9 5.8 15 6.1 11 9.3 12.3 14.3"/>',
  // 外部打开／在资源管理器中定位：权威 expui/ide/externalLink.svg 是**角 + 斜向箭头、没有方框**
  // （旧版那个带方框的 "在新窗口打开" 图形不是 New UI 的形态）。
  "external-link": '<path d="M5.5 5.5H10.5V10.5M9.65 6.35 4.5 11.5"/>',
  "list-tree": '<path d="M2 3v10M2 3h3M2 8h3M2 13h3M8 3h6M8 8h6M8 13h6"/>',
  "wrap-text": '<path d="M2 3h12M2 7h9a3 3 0 0 1 0 6H7l2-2M7 13l2 2M2 13h2"/>',
  "chevron-down": '<path d="m4.5 6.25 3.5 3.5 3.5-3.5"/>',
  "refresh-cw": '<path d="M1 8l1.83 1.88L4.7 8 M15 8l-1.83-1.88L11.3 8 M2.83 9.88A5.5 5.5 0 0 1 10.75 3.24 M13.17 6.12A5.5 5.5 0 0 1 5.25 12.76"/>',
  "git-compare-arrows": '<path d="M7 4h8 M10 1 7 4l3 3 M1 12h8 M6 9l3 3-3 3"/>',
  "undo-2": '<path d="M3 5H10.5a4 4 0 0 1 0 8H5.5M5.5 1.5 1.8 5l3.7 3.5"/>',
  "download": trayArrowShape,
  "eye": '<circle cx="8" cy="8" r="1.5"/><path d="M8 11.5C5.62351 11.5 3.2737 9.94494 2.53088 8C3.2737 6.05506 5.62351 4.5 8 4.5C10.3765 4.5 12.7263 6.05506 13.4691 8C12.7263 9.94494 10.3765 11.5 8 11.5Z"/>',
  "locate-fixed": '<path fill="currentColor" stroke="none" fill-rule="evenodd" clip-rule="evenodd" d="M8.5 5V2.02054C11.4149 2.26101 13.739 4.5851 13.9795 7.5H11C10.7239 7.5 10.5 7.72386 10.5 8S10.7239 8.5 11 8.5H13.9795C13.739 11.4149 11.4149 13.739 8.5 13.9795V11C8.5 10.7239 8.27614 10.5 8 10.5S7.5 10.7239 7.5 11V13.9795C4.5851 13.739 2.26101 11.4149 2.02054 8.5H5C5.27614 8.5 5.5 8.27614 5.5 8S5.27614 7.5 5 7.5H2.02054C2.26101 4.5851 4.5851 2.26101 7.5 2.02054V5C7.5 5.27614 7.72386 5.5 8 5.5S8.5 5.27614 8.5 5ZM1 8C1 4.13401 4.13401 1 8 1S15 4.13401 15 8 11.866 15 8 15 1 11.866 1 8Z"/>',
  "fold-vertical": '<path d="M4.5 2.5 8 6l3.5-3.5M4.5 13.5 8 10l3.5 3.5"/>',
  // Changes 树右上角的展开/折叠图标：参考实机是上下两个相背/相向的 chevron，
  // 不是 history-expand 的竖线箭头，也不是 fold-vertical 的内向双箭头。
  "expand-all": '<path d="M4.5 6.5 8 3l3.5 3.5M4.5 9.5 8 13l3.5-3.5"/>',
  "collapse-all": '<path d="M4.5 3.5 8 7l3.5-3.5M4.5 12.5 8 9l3.5 3.5"/>',
  // expui/fileTypes/shell.svg 的圆角外框与 1.2px 提示符/下划线几何。
  "square-terminal": '<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M7.5 10.5h3M4.5 9.5 6.5 7.5 4.5 5.5"/>',
  // 历史与 Git 历史是两个不同图形：前者是「时钟」（general/history.svg），后者是 VCS 工具窗口的「两空心节点分支图」
  // （toolwindows/vcs.svg，design-system §7.2 的「Git 历史」一行）；标题栏分支芯片用的是 vcs/branch.svg 的三实心圆盘。
  "history": '<circle cx="8" cy="8" r="6.5"/><path d="M8 5V8L10.5 9.5"/>',
  "git-history": '<circle cx="4.5" cy="4" r="2"/><path d="M4.5 11.5H8.5C9.60457 11.5 10.5 10.6046 10.5 9.5V8"/><path d="M4.5 6.5V14.5"/><circle cx="10.5" cy="6" r="2"/>',
  "rename": '<path d="M3 13 5 5l8 8H3Zm2-8 3 3m1-7 4 4"/>',
  "clone": '<g stroke-width="1"><path d="M1.5 5h5l1.5 1.5h6.5v7h-13Z"/><circle cx="6" cy="9" r="1.4"/><circle cx="11" cy="11" r="1.4"/><path d="M7.2 9.8 9.8 10.4"/></g>',
  "conflict": '<g stroke-width="1"><path d="M3 1.5h7l3 3v10H3Z M10 1.5v3h3M8 7v4"/><circle cx="8" cy="13" r=".8"/></g>',
};
// 工具轨采用独立的 20px 资源几何；不能把 16px 图形放大后当作同一图标。
const railIconShapes = {
  "search": '<path fill-rule="evenodd" d="M16 9C16 10.6478 15.4307 12.1625 14.478 13.3584C14.5086 13.3812 14.5379 13.4065 14.5657 13.4343L18.5657 17.4343C18.8781 17.7467 18.8781 18.2533 18.5657 18.5657S17.7467 18.8781 17.4343 18.5657L13.4343 14.5657C13.4065 14.5379 13.3812 14.5086 13.3584 14.478C12.1625 15.4307 10.6478 16 9 16C5.13401 16 2 12.866 2 9S5.13401 2 9 2 16 5.13401 16 9ZM14.5 9C14.5 12.0376 12.0376 14.5 9 14.5S3.5 12.0376 3.5 9 5.96243 3.5 9 3.5 14.5 5.96243 14.5 9Z"/>',
  "square-terminal": '<rect x="1.75" y="2.75" width="16.5" height="14.5" rx="1.25" fill="none" stroke="currentColor"/><path d="M5.75 11.75 8.5 9 5.75 6.25" fill="none" stroke="currentColor"/><path d="M9 13.2788C9 12.8646 9.33579 12.5288 9.75 12.5288L14.25 12.5a.75.75 0 0 1 0 1.5L9.75 14.0288C9.33579 14.0288 9 13.693 9 13.2788Z"/>',
  "folder": '<path d="M10.5199 5.57617 10.7285 5.75H17a1.25 1.25 0 0 1 1.25 1.25v8.1667c0 .9004-.697 1.5833-1.5 1.5833H3.25c-.803 0-1.5-.6829-1.5-1.5833V4.83333c0-.90039.69705-1.58333 1.5-1.58333h4.38795c.05848 0 .11512.0205.16005.05794Z" fill="none" stroke="currentColor"/>',
  "git-commit-horizontal": '<path fill-rule="evenodd" d="M19.25 9.25C19.6642 9.25 20 9.58579 20 10S19.6642 10.75 19.25 10.75H13.9298C13.5787 12.6006 11.9528 14 10 14S6.42125 12.6006 6.0702 10.75H.75C.335787 10.75 0 10.4142 0 10S.335787 9.25 .75 9.25H6.0702C6.42125 7.39935 8.04721 6 10 6S13.5787 7.39935 13.9298 9.25ZM10 12.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5Z"/>',
  "git-history": '<path fill-rule="evenodd" d="M7.5 4.5C7.5 5.60457 6.60457 6.5 5.5 6.5S3.5 5.60457 3.5 4.5 4.39543 2.5 5.5 2.5 7.5 3.39543 7.5 4.5ZM9 4.5C9 6.17556 7.82259 7.57612 6.25 7.91946V13.25H9.5C10.2092 13.25 10.7035 13.2496 11.0904 13.2232 11.4706 13.1973 11.692 13.1487 11.861 13.0787 12.4124 12.8504 12.8504 12.4124 13.0787 11.861 13.1487 11.692 13.1973 11.4706 13.2232 11.0904 13.244 10.7848 13.2487 10.4121 13.2497 9.91939C11.6773 9.57594 10.5 8.17546 10.5 6.5C10.5 4.567 12.067 3 14 3S17.5 4.567 17.5 6.5C17.5 8.17565 16.3225 9.57626 14.7498 9.91951C14.7488 10.4185 14.7439 10.8379 14.7197 11.1925 14.6886 11.6491 14.6229 12.0528 14.4645 12.4351 14.0839 13.3539 13.3539 14.0839 12.4351 14.4645 12.0528 14.6229 11.6491 14.6886 11.1925 14.7197 10.7485 14.75 10.203 14.75 9.52664 14.75H6.25V18a.75.75 0 0 1-1.5 0V7.91946C3.17741 7.57612 2 6.17556 2 4.5C2 2.567 3.567 1 5.5 1S9 2.567 9 4.5ZM16 6.5a2 2 0 1 0-4 0 2 2 0 0 0 4 0Z"/>',
};
function icon(name, rail = false) {
  if (rail && Object.hasOwn(railIconShapes, name)) {
    return `<svg class="augit-toolbar-icon" viewBox="0 0 20 20" fill="currentColor" stroke="none" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" data-augit-icon="${name}">${railIconShapes[name]}</svg>`;
  }
  if (name === "none") return '<span class="menu-icon-empty" aria-hidden="true"></span>';
  if (name === "folder-open") return treeFolderIcon();
  if (name === "lock") {
    return '<svg class="augit-toolbar-icon" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1" aria-hidden="true" data-augit-icon="lock"><path d="M3 5V3a3 3 0 0 1 6 0v2"/><rect x="1" y="5" width="10" height="7"/></svg>';
  }
  if (name === "file-warning") {
    return '<svg class="augit-toolbar-icon" viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1" aria-hidden="true" data-augit-icon="file-warning"><path d="M3 1h8l4 4v12H3Z M11 1v4h4M9 7v4"/><circle cx="9" cy="14" r="1"/></svg>';
  }
  if (!Object.hasOwn(toolbarIconShapes, name)) throw new Error(`视觉稿未登记图标：${name}`);
  return `<svg class="augit-toolbar-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" data-augit-icon="${name}">${toolbarIconShapes[name]}</svg>`;
}

const escapeHtml = (value) => String(value ?? "")
  .replaceAll("&", "&amp;")
  .replaceAll("<", "&lt;")
  .replaceAll(">", "&gt;")
  .replaceAll('"', "&quot;");

function codeLineHeight(family, size, scale = window.devicePixelRatio || 1) {
  const firstFamily = String(family).split(',')[0].trim().replaceAll('"', '').replaceAll("'", '');
  const bundledLoaded = [...document.fonts].some(face => face.family.replaceAll('"', '') === 'JetBrains Mono' && face.style === 'normal' && face.weight === '400' && face.status === 'loaded');
  if (firstFamily === 'JetBrains Mono' && bundledLoaded) {
    // Java float乘法在18/37字号恰好越过整数边界，须保留单精度语义。
    return Math.ceil(Math.fround((Math.ceil(size * 1.02) + Math.ceil(size * .3)) * Math.fround(1.2)));
  }
  const context = document.createElement("canvas").getContext("2d");
  context.font = `${size}px ${family}`;
  const metrics = context.measureText("Ag");
  const height = metrics.fontBoundingBoxAscent + metrics.fontBoundingBoxDescent;
  return Math.ceil(Math.ceil(height * scale) * 1.2) / scale;
}

function dialog(title, body, footer, wide = false, extraClass = "") {
  // scrim 与对话框作为同一个覆盖层整体替换，避免局部刷新后残留其一。
  // 远端使用已批准的实机标题结构，品牌仍为Augit自身标记。
  const remote = extraClass.split(' ').some(name => name === 'remote-dialog' || name === 'remote-define-dialog');
  const rollback = extraClass.split(' ').some(name => name === 'rollback-dialog');
  const heading = remote
    ? `<span class="brand-mark" aria-hidden="true">A</span><span class="remote-title">${title}</span>`
    : rollback
      ? `<span class="brand-mark" aria-hidden="true">A</span><span class="rollback-title">${title}</span><span class="grow"></span>`
      : `<span>${title}</span><span class="grow"></span>`;
  return `<div class="overlay-layer" data-augit-overlay><div class="scrim"></div><section class="dialog ${wide ? "wide" : ""} ${extraClass}" role="dialog" aria-label="${title}"><div class="dialog-header">${heading}<a class="icon-button" href="main-project.html" aria-label="Close">${icon("x")}</a></div><div class="dialog-body">${body}</div><div class="dialog-footer"><span class="footer-help"></span>${footer}</div></section></div>`;
}
