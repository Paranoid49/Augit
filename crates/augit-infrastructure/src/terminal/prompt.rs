//! 基于提示符的轻量前台命令判定。
//!
//! 它只回答“输入过命令后是否可能仍在运行”，不替代 Job Object 的活跃进程计数。
//! 判定规则与旧实现一致，并跨输出分片保持 ANSI 转义解析状态。

use std::collections::VecDeque;

const MAXIMUM_TAIL_LENGTH: usize = 1024;

#[derive(Debug, Clone)]
pub struct TerminalPromptTracker {
    shell_id: String,
    plain_tail: VecDeque<char>,
    escape_state: u8,
    may_be_running: bool,
}

impl TerminalPromptTracker {
    pub fn new(shell_id: impl Into<String>) -> Self {
        Self {
            shell_id: shell_id.into(),
            plain_tail: VecDeque::with_capacity(MAXIMUM_TAIL_LENGTH + 1),
            escape_state: 0,
            may_be_running: false,
        }
    }

    pub fn shell_id(&self) -> &str {
        &self.shell_id
    }

    /// 仅在输入包含回车或换行时视为提交了命令。
    pub fn may_be_running(&self) -> bool {
        self.may_be_running
    }

    pub fn on_input(&mut self, input: &str) {
        if input.contains(['\r', '\n']) {
            self.may_be_running = true;
        }
    }

    /// 消费一段原始终端输出，包括 ANSI CSI / OSC 序列。
    pub fn on_output(&mut self, output: &str) {
        for character in output.chars() {
            // ESC \ 为 OSC 的字符串终止符（ST）。
            if self.escape_state == 3 {
                if character == '\u{0007}' {
                    self.escape_state = 0;
                } else if character == '\u{001b}' {
                    self.escape_state = 4;
                }
                continue;
            }

            if self.escape_state == 4 {
                self.escape_state = if character == '\\' { 0 } else { 3 };
                continue;
            }

            // CSI 在第一个位于 @..~ 的终止字节结束。
            if self.escape_state == 2 {
                if ('@'..='~').contains(&character) {
                    self.escape_state = 0;
                }
                continue;
            }

            if self.escape_state == 1 {
                self.escape_state = match character {
                    '[' => 2,
                    ']' => 3,
                    _ => 0,
                };
                continue;
            }

            if character == '\u{001b}' {
                self.escape_state = 1;
                continue;
            }

            if character != '\r' && (character >= ' ' || matches!(character, '\n' | '\t')) {
                self.plain_tail.push_back(character);
            }
        }

        while self.plain_tail.len() > MAXIMUM_TAIL_LENGTH {
            self.plain_tail.pop_front();
        }

        let text: String = self.plain_tail.iter().collect();
        if Self::ends_with_prompt(&self.shell_id, &text) {
            self.may_be_running = false;
        }
    }

    fn ends_with_prompt(shell_id: &str, text: &str) -> bool {
        let line = text.rsplit('\n').next().unwrap_or(text);
        match shell_id {
            crate::terminal::TerminalShellIds::WINDOWS_POWERSHELL
            | crate::terminal::TerminalShellIds::POWERSHELL7 => {
                let starts_like_powershell =
                    line.len() >= 3 && line.as_bytes()[..3].eq_ignore_ascii_case(b"PS ");
                starts_like_powershell && (line.ends_with("> ") || line.ends_with('>'))
            }
            crate::terminal::TerminalShellIds::COMMAND_PROMPT => {
                line.contains(":\\") && (line.ends_with("> ") || line.ends_with('>'))
            }
            crate::terminal::TerminalShellIds::GIT_BASH
            | crate::terminal::TerminalShellIds::WSL => {
                line.ends_with("$ ") || line.ends_with("# ")
            }
            _ => {
                line.ends_with("> ")
                    || line.ends_with("$ ")
                    || line.ends_with("# ")
                    || line.ends_with("% ")
            }
        }
    }
}
