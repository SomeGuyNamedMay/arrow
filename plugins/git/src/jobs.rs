//! Running git (and, to draft commit messages, Claude Code).
//!
//! A job is one program run. Its output arrives in pieces as events; once it
//! exits, its [`Then`] says what was waiting for the result. Plugins can't
//! block on a program, so everything that needs git's answer is a `Then`.

use std::collections::HashMap;

use crate::Git;
use crate::arrow::plugin::editor as ed;
use crate::arrow::plugin::process::{self, Command};
use crate::arrow::plugin::types::{OutputStream, ProcessExit, ProcessOutput};

/// What to do with a job's result.
pub enum Then {
    Status,
    /// The staged text of a file (for its signs).
    Index(String),
    /// A file's diff, for the status panel (by the row's value).
    InlineDiff(String),
    /// Something changed the repository: say `message` (or the error), look
    /// again, and if `worktree`, reload changed files.
    Changed { message: String, worktree: bool },
    /// A diff to show in the buffer with this name.
    DiffBuffer(String),
    Commit,
    /// Everything was staged (`add -A`) so this message could be committed.
    StagedAllToCommit(String),
    LastMessage,
    /// The staged diff, to send to Claude Code for a message.
    DraftDiff,
    /// Claude Code's message.
    Draft,
    Log(Option<String>),
    Branches,
    Stashes,
    Remote(crate::remote::Kind),
    Blame(String),
}

impl Then {
    /// The repository changed, files on disk didn't.
    pub fn changed(message: &str) -> Self {
        Self::Changed {
            message: message.to_string(),
            worktree: false,
        }
    }

    /// Files on disk changed too.
    pub fn worktree(message: &str) -> Self {
        Self::Changed {
            message: message.to_string(),
            worktree: true,
        }
    }
}

/// What a program said, once it's done.
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// The error to show: git's last word on stderr, or the exit code.
    pub fn error(&self) -> String {
        let said = self.stderr.lines().rev().find(|line| !line.trim().is_empty());
        match said {
            Some(line) => line.trim().trim_start_matches("error: ").trim_start_matches("fatal: ").to_string(),
            None => format!("failed ({})", self.code.map_or("killed".to_string(), |c| c.to_string())),
        }
    }
}

struct Job {
    then: Then,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[derive(Default)]
pub struct Jobs {
    running: HashMap<u32, Job>,
}

impl Jobs {
    pub fn output(&mut self, output: ProcessOutput) {
        if let Some(job) = self.running.get_mut(&output.id) {
            match output.stream {
                OutputStream::Stdout => job.stdout.extend(output.data),
                OutputStream::Stderr => job.stderr.extend(output.data),
            }
        }
    }

    /// A program ended: what was waiting for it, and what it said.
    pub fn exited(&mut self, exit: ProcessExit) -> Option<(Then, Output)> {
        let job = self.running.remove(&exit.id)?;
        let output = Output {
            code: exit.code,
            stdout: String::from_utf8_lossy(&job.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&job.stderr).into_owned(),
        };
        Some((job.then, output))
    }

    /// Whether a job of this kind is running (so it isn't started twice).
    pub fn running(&self, wanted: impl Fn(&Then) -> bool) -> bool {
        self.running.values().any(|job| wanted(&job.then))
    }
}

/// Run git with `args`, writing `stdin` to it if given.
pub fn git(g: &mut Git, args: &[&str], stdin: Option<&str>, then: Then) {
    // No colors or quoted paths in the output; never wait for a password.
    // And no optional locks: `status` (run every few seconds) and `diff`
    // otherwise take .git/index.lock to refresh git's cache of file stats,
    // which makes the user's own `git commit` fail if it lands at the same
    // moment, and leaves the lock behind if Arrow is killed meanwhile.
    // Commands that change the index still lock it, as they must.
    let mut all = vec!["--no-optional-locks", "-c", "color.ui=false", "-c", "core.quotepath=false"];
    all.extend_from_slice(args);
    run(g, "git", &all, stdin, then);
}

/// Run any program the plugin may run.
pub fn run(g: &mut Git, program: &str, args: &[&str], stdin: Option<&str>, then: Then) {
    let command = Command {
        program: program.to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: None,
        env: vec![("GIT_TERMINAL_PROMPT".to_string(), "0".to_string())],
    };
    match process::spawn(&command) {
        Ok(id) => {
            if let Some(input) = stdin {
                let _ = process::write(id, input.as_bytes());
            }
            process::close_stdin(id);
            g.jobs.running.insert(id, Job {
                then,
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        }
        Err(error) => ed::message(&format!("{program}: {error}")),
    }
}
