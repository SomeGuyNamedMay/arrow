//! The terminal's settings: which shell to run, and how tall the panel is.
//! The config plugin sets them (WIT `config.set-terminal`); the transcript
//! path is the host's own.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalConfig {
    /// The program to run. `None` picks the platform's usual shell.
    pub shell: Option<String>,
    pub args: Vec<String>,
    /// Height of the panel, in lines.
    pub rows: u16,
    /// Where the transcript is kept between runs, so the terminal's history
    /// survives a restart. `None` keeps nothing.
    pub transcript: Option<PathBuf>,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            shell: None,
            args: Vec::new(),
            rows: 12,
            transcript: None,
        }
    }
}

impl TerminalConfig {
    /// Keep the transcript in `dir/state/terminal.log`.
    pub fn with_transcript_in(mut self, dir: &Path) -> Self {
        self.transcript = Some(dir.join("state").join("terminal.log"));
        self
    }

    /// The program and arguments to start.
    pub fn command(&self) -> (String, Vec<String>) {
        match &self.shell {
            Some(shell) => (shell.clone(), self.args.clone()),
            None if cfg!(windows) => ("powershell.exe".to_string(), vec!["-NoLogo".to_string()]),
            None => (
                std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string()),
                self.args.clone(),
            ),
        }
    }
}
