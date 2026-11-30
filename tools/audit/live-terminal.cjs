// 既有终端完整回归；由主套件与终端定向套件共用。
module.exports = async function verifyTerminal({ openScene, check }) {
    // ---- 规格 §7.16：终端按需单会话——运行时点入口必须真的建立会话 ----
    // 用户实测"左下角终端点开卡死"：实测（真机 CDP 探针）窗口并未无响应
    // （IsHungAppWindow=false、evaluate 4ms），而是 `.terminal-view` 里根本没有 xterm：
    // 会话从未创建。根因：startTerminal() 只在 `--scene terminal` 启动路径上调用。
    {
      const tmScene = await openScene('scene=main-project&theme=dark');
      const tm = tmScene;
      await tm.page.waitForFunction('window.__augitGitReady === true', null, { timeout: 20000 });
      await tm.page.waitForTimeout(500);
      // 失败时打印现场：终端这条链路此前在 harness 里完全没有桩，第一次跑必须能自解释。
      const terminalState = () => tm.page.evaluate(() => ({
        shell: window.__augitTerminalShell || null,
        ready: !!window.__augitTerminalReady,
        calls: (window.__augitTerminalCalls || []).slice(-10),
        host: !!document.querySelector('.terminal-view'),
        xterm: !!document.querySelector('.terminal-view .xterm'),
        terminalFn: typeof window.Terminal,
        fitFn: typeof (window.FitAddon && window.FitAddon.FitAddon),
        bottom: window.__augitLive && window.__augitLive.layout ? window.__augitLive.layout.bottom : null,
        collapsed: window.__augitLive && window.__augitLive.layout ? window.__augitLive.layout.collapsed : null,
        err: window.__augitError || null,
      }));
      const tryWait = async (label, expression, timeout = 10000) => {
        try {
          await tm.page.waitForFunction(expression, null, { timeout });
        } catch {
          throw new Error(label + ' 超时 state=' + JSON.stringify(await terminalState())
            + ' pageErrors=' + JSON.stringify(tmScene.errors.slice(0, 2)));
        }
      };
      await tm.page.evaluate(() => {
        window.__terminalCalls = [];
        window.__terminalWrites = [];
        window.__terminalStops = 0;
        window.__terminalReadDelays = 120;   // 让轮询间隔短于一次往返，检验并发守卫
      });
      await tm.page.locator('.tool-rail .rail-button[aria-label="Terminal"]').click();
      await tryWait('终端建立会话', 'window.__augitTerminalShell === "Windows PowerShell"');
      await tryWait('终端挂载 xterm', '!!document.querySelector(".terminal-view .xterm")');
      await tm.page.waitForTimeout(900);
      const opened = await tm.page.evaluate(() => ({
        host: !!document.querySelector('.terminal-view'),
        xterm: !!document.querySelector('.terminal-view .xterm'),
        screen: !!document.querySelector('.terminal-view .xterm-screen'),
        starts: (window.__terminalCalls || []).filter((m) => m === 'terminal/start').length,
        reads: (window.__terminalCalls || []).filter((m) => m === 'terminal/read').length,
        bottom: window.__augitLive.layout.bottom,
        err: window.__augitError || null,
      }));
      check('§7.16 运行时点终端入口真的建立会话（挂载 xterm 且只 start 一次）: ' + JSON.stringify(opened),
        opened.host === true && opened.xterm === true && opened.screen === true
          && opened.starts === 1 && opened.reads > 0 && opened.bottom === 'terminal' && opened.err === null);
      check('§7.16 终端轮询不堆积在途请求（并发上限 1）: '
        + JSON.stringify(await tm.page.evaluate(() => window.__terminalMaxInFlight)),
      (await tm.page.evaluate(() => window.__terminalMaxInFlight)) === 1);

      // 输入经 xterm 交给宿主（真实键盘事件）
      await tm.page.locator('.terminal-view').click();
      await tm.page.keyboard.type('dir');
      await tm.page.waitForTimeout(400);
      const typed = await tm.page.evaluate(() => (window.__terminalWrites || []).join(''));
      check('§7.16 终端输入经宿主写入: ' + JSON.stringify(typed), typed.includes('dir'));

      // 宿主输出进入正文（真实渲染到 .xterm-rows）
      await tm.page.evaluate(() => { window.__terminalSession.buffer += 'augit-shell-output\r\n'; });
      await tryWait('终端显示宿主输出', 'document.querySelector(".terminal-view").textContent.includes("augit-shell-output")');
      check('§7.16 终端正文显示宿主输出', true);

      // 没有前台命令：关闭直接结束会话并收起
      await tm.page.locator('.terminal-tool [aria-label="Close Terminal"]').click();
      await tryWait('关闭后收起面板', '!document.querySelector(".terminal-tool")');
      const closed = await tm.page.evaluate(() => ({
        stops: window.__terminalStops || 0,
        bottom: window.__augitLive.layout.bottom,
        confirm: !!document.querySelector('.terminal-close-dialog'),
      }));
      check('§7.16 无前台命令时关闭终端：直接结束会话并收起（不弹确认）: ' + JSON.stringify(closed),
        closed.stops === 1 && closed.bottom === '' && closed.confirm === false);

      // 有前台命令：先确认；取消不结束会话，确认才结束
      await tm.page.locator('.tool-rail .rail-button[aria-label="Terminal"]').click();
      await tryWait('重开后重新挂载 xterm', '!!document.querySelector(".terminal-view .xterm")');
      await tm.page.evaluate(() => { window.__terminalStops = 0; window.__terminalForeground = true; });
      await tm.page.locator('.terminal-tool [aria-label="Close Terminal"]').click();
      await tm.page.waitForSelector('.terminal-close-dialog', { timeout: 8000 });
      const asking = await tm.page.evaluate(() => ({
        stops: window.__terminalStops || 0,
        text: document.querySelector('.terminal-close-dialog').textContent,
      }));
      check('§7.16 有前台命令时先确认且未结束会话: ' + JSON.stringify([asking.stops, asking.text.slice(0, 40)]),
        asking.stops === 0 && asking.text.includes('Do you want to terminate'));
      await tm.page.locator('.terminal-close-dialog [data-terminal-close="cancel"]').click();
      await tm.page.waitForTimeout(400);
      const kept = await tm.page.evaluate(() => ({
        stops: window.__terminalStops || 0,
        dialog: !!document.querySelector('.terminal-close-dialog'),
        tool: !!document.querySelector('.terminal-tool'),
      }));
      check('§7.16 取消后保留终端: ' + JSON.stringify(kept),
        kept.stops === 0 && kept.dialog === false && kept.tool === true);
      await tm.page.locator('.terminal-tool [aria-label="Close Terminal"]').click();
      await tm.page.waitForSelector('.terminal-close-dialog', { timeout: 8000 });
      await tm.page.locator('.terminal-close-dialog [data-terminal-close="confirm"]').click();
      await tryWait('确认后收起面板', '!document.querySelector(".terminal-tool")');
      const ended = await tm.page.evaluate(() => ({ stops: window.__terminalStops || 0, bottom: window.__augitLive.layout.bottom }));
      check('§7.16 确认后结束会话并收起: ' + JSON.stringify(ended), ended.stops === 1 && ended.bottom === '');

      // 隐藏：只收起面板，会话保留（再次打开即恢复同一会话与同一段正文）
      // 注意：上一步是"确认关闭"，会话已结束并重建；因此 starts/正文 必须在**同一会话内**比较。
      await tm.page.locator('.tool-rail .rail-button[aria-label="Terminal"]').click();
      await tryWait('隐藏前 xterm 在位', '!!document.querySelector(".terminal-view .xterm")');
      await tm.page.evaluate(() => {
        window.__terminalStops = 0;
        window.__terminalForeground = false;
        window.__terminalSession.buffer += 'hide-marker\r\n';
      });
      await tryWait('隐藏前正文已渲染', 'document.querySelector(".terminal-view").textContent.includes("hide-marker")');
      const startsBeforeHide = await tm.page.evaluate(() =>
        (window.__terminalCalls || []).filter((m) => m === 'terminal/start').length);
      await tm.page.locator('.terminal-tool [aria-label="Hide Terminal"]').click();
      await tryWait('隐藏后收起面板', '!document.querySelector(".terminal-tool")');
      const hidden = await tm.page.evaluate(() => ({ stops: window.__terminalStops || 0 }));
      await tm.page.locator('.tool-rail .rail-button[aria-label="Terminal"]').click();
      await tryWait('恢复后 xterm 在位', '!!document.querySelector(".terminal-view .xterm")');
      const restored = await tm.page.evaluate(() => ({
        stops: window.__terminalStops || 0,
        starts: (window.__terminalCalls || []).filter((m) => m === 'terminal/start').length,
        text: document.querySelector('.terminal-view').textContent.includes('hide-marker'),
      }));
      check('§7.16 隐藏只收起面板、同一会话与正文保留: ' + JSON.stringify([hidden.stops, startsBeforeHide, restored]),
        hidden.stops === 0 && restored.stops === 0 && restored.starts === startsBeforeHide && restored.text === true);
      await tm.page.evaluate(() => { window.__terminalReadDelays = 0; });

      // ---- §7.16 第 6 条：宿主在页面 ready 前就产出的提示符/输出，终端显示后必须保留 ----
      await tm.page.evaluate(() => { window.__terminalForeground = false; });
      await tm.page.locator('.terminal-tool [aria-label="Close Terminal"]').click();
      await tryWait('关闭后收起面板', '!document.querySelector(".terminal-tool")');
      await tm.page.evaluate(() => {
        window.__terminalBootOutput = 'BOOT-PROMPT-BEFORE-READY\r\n';
        window.__terminalCalls = [];
      });
      await tm.page.locator('.tool-rail .rail-button[aria-label="Terminal"]').click();
      await tryWait('ready 前的输出在终端显示', 'document.querySelector(".terminal-view").textContent.includes("BOOT-PROMPT-BEFORE-READY")', 30000);
      const bootOutput = await tm.page.evaluate(() => ({
        shown: document.querySelector('.terminal-view').textContent.includes('BOOT-PROMPT-BEFORE-READY'),
        ready: !!window.__augitTerminalReady,
      }));
      check('§7.16 ready 前的提示符/输出在终端显示后保留: ' + JSON.stringify(bootOutput),
        bootOutput.shown === true && bootOutput.ready === true);
      await tm.page.evaluate(() => { window.__terminalBootOutput = ''; });

      // ---- §7.16 第 3 条：启动中关闭 ⇒ 晚到成功不得复活终端，且要释放刚启动的 Shell ----
      await tm.page.evaluate(() => {
        window.__terminalForeground = false;
        window.__terminalStops = 0;
        window.__terminalStartDelayMs = 700;   // 让 terminal/start 处于在途
        window.__augitError = null;
      });
      await tm.page.locator('.terminal-tool [aria-label="Close Terminal"]').click();
      await tryWait('关闭后收起面板', '!document.querySelector(".terminal-tool")');
      await tm.page.evaluate(() => { window.__terminalStops = 0; window.__terminalCalls = []; });
      await tm.page.locator('.tool-rail .rail-button[aria-label="Terminal"]').click();
      await tm.page.waitForTimeout(150);       // 启动在途，先不完成
      await tm.page.locator('.terminal-tool [aria-label="Close Terminal"]').click();
      await tm.page.waitForTimeout(1400);      // 等晚到的 terminal/start 收尾
      const lateStart = await tm.page.evaluate(() => ({
        stops: window.__terminalStops || 0,
        starts: (window.__terminalCalls || []).filter((m) => m === 'terminal/start').length,
        ready: !!window.__augitTerminalReady,
        tool: !!document.querySelector('.terminal-tool'),
        bottom: window.__augitLive.layout.bottom,
        err: window.__augitError || null,
      }));
      check('§7.16 启动中关闭：晚到的启动作废并释放刚启动的 Shell: ' + JSON.stringify(lateStart),
        lateStart.starts === 1 && lateStart.stops === 2 && lateStart.ready === false
          && lateStart.tool === false && lateStart.bottom === '');
      await tm.page.evaluate(() => { window.__terminalStartDelayMs = 0; window.__terminalCalls = []; });
      await tm.page.locator('.tool-rail .rail-button[aria-label="Terminal"]').click();
      await tryWait('重开后建立新请求', 'window.__augitTerminalShell === "Windows PowerShell" && !!document.querySelector(".terminal-view .xterm")');
      const reopenedAfterCancel = await tm.page.evaluate(() => ({
        starts: (window.__terminalCalls || []).filter((m) => m === 'terminal/start').length,
        ready: !!window.__augitTerminalReady,
      }));
      check('§7.16 关闭后立即重开建立新请求: ' + JSON.stringify(reopenedAfterCancel),
        reopenedAfterCancel.starts === 1 && reopenedAfterCancel.ready === true);
      await tm.page.evaluate(() => { window.__terminalForeground = false; });
      await tm.page.locator('.terminal-tool [aria-label="Close Terminal"]').click();
      await tryWait('收尾关闭终端', '!document.querySelector(".terminal-tool")');
      await tm.page.close();
    }

};
