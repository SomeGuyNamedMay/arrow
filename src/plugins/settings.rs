//! What the config plugin sets (WIT `config` interface), kept on
//! [`Core`](super::Core) for the parts of Arrow that use it.
//!
//! The config plugin is `config.wasm` in the user config directory. Arrow
//! loads it after the bundled plugins and before the user's others, and only
//! it may call the `config` functions ([`Core::config_plugin`]
//! records which plugin that is). Settings it doesn't touch keep their
//! defaults. The chosen theme goes to [`super::Themes`] and the status bar's
//! layout to [`super::Status`]; the rest is kept here, each group with a
//! revision number so its user can tell when to pick up a change:
//!
//! - languages, and the theme's capture colors (which [`super::Themes`]
//!   puts here): the session rebuilds its syntax;
//! - the terminal: the window's terminal panel takes it for its next shell;
//! - permissions: the plugin host widens what each plugin may run.
//!
//! [`Core::config_plugin`]: super::Core::config_plugin

use std::collections::HashMap;

use iced::Color;

use super::Programs;
use crate::syntax::LanguageConfig;
use crate::terminal::TerminalConfig;

#[derive(Default)]
pub struct Settings {
    pub languages: Vec<LanguageConfig>,
    /// Colors for tree-sitter capture names, on top of the defaults: the
    /// theme in use's, set by [`super::Themes::apply`].
    pub syntax_colors: Vec<(String, Color)>,
    pub syntax_revision: u64,
    /// The shell and panel height. Its transcript path is the host's.
    pub terminal: TerminalConfig,
    pub terminal_revision: u64,
    /// Programs each plugin may run, by plugin name, on top of a bundled
    /// plugin's own.
    pub permissions: HashMap<String, Programs>,
    pub permissions_revision: u64,
}

impl Settings {
    pub fn add_language(&mut self, language: LanguageConfig) {
        self.languages.retain(|l| l.name != language.name);
        self.languages.push(language);
        self.syntax_revision += 1;
    }

    pub fn set_terminal(&mut self, shell: Option<String>, args: Vec<String>, rows: u16) {
        self.terminal = TerminalConfig {
            shell,
            args,
            rows: rows.clamp(3, 200),
            transcript: None,
        };
        self.terminal_revision += 1;
    }

    pub fn allow_programs(&mut self, plugin: String, programs: Programs) {
        self.permissions.insert(plugin, programs);
        self.permissions_revision += 1;
    }
}
