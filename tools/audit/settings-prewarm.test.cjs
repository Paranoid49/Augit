// 预热必须等待主内容；显式打开不受预热门槛约束，关闭后仍排队重建。
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
test('原生预热仅由内容就绪和已用设置关闭触发', () => {
  const shell = fs.readFileSync('src/Augit.Shell/ShellWindow.cs', 'utf8');
  const settings = fs.readFileSync('src/Augit.Shell/ShellWindow.Settings.cs', 'utf8');
  assert.equal((shell.match(/ScheduleSettingsPrewarm\(/g) || []).length, 1);
  assert.match(shell, /case "window\/content-ready":[\s\S]*?if \(!_mainContentReady\)[\s\S]*?_mainContentReady = true;[\s\S]*?ScheduleSettingsPrewarm\(\)/);
  assert.match(settings, /ScheduleSettingsPrewarm\(int delayMilliseconds = 0\)/);
  assert.match(settings, /if \(_settingsOwner is not null \|\| _disposed \|\| !_mainContentReady \|\| _settingsChild is not null\)/);
  const open = settings.slice(settings.indexOf('private void OpenSettingsWindow('), settings.indexOf('private void PositionSettingsWindow('));
  assert.ok(!open.includes('_mainContentReady'));
  assert.ok(settings.includes('owner.ScheduleSettingsPrewarm();'));
});
