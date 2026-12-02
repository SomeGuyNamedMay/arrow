//! The session: the editor, its plugins and its menus.
//!
//! A key press becomes a command through the keymaps plugins registered; the
//! command runs in its plugin; then the events it caused (buffer, selection and
//! mode changes) go to the plugins that subscribed, along with any commands
//! plugins queued, until nothing is left. Finally the syntax tree catches up.
//! Everything here is async, so the window runs it in a task off the UI thread.

use ropey::Rope;

use crate::components::keys::{EditorKey, KeyChord, KeyPress};
use crate::components::text_editor::{Selection, TextEditor};
use crate::config::{user_cache_dir, user_config_dir};
use iced::futures::channel::mpsc::UnboundedReceiver;

use crate::plugins::{
    Core, Event, EventKind, External, Lookup, MenuKey, PanelId, PluginHost, ProcessEvent, Scroll, UiAction,
    UiEvent,
};
use crate::syntax::{Languages, Syntax};

#[cfg(test)]
pub(crate) mod tests;
mod write;

/// Commands provided by the app itself: they control the window, or reach
/// outside the plugins' sandbox.
const APP_COMMANDS: &[(&str, &str)] = &[
    ("quit", "Close Arrow"),
    ("panel-focus", "Move the keys to the next panel, or back to the editor"),
    ("write", "Save the buffer to its file (or to the path given)"),
    ("reload", "Read the buffer's file again (`reload !` throws away unsaved changes)"),
    ("reload-all", "Read again every open file without unsaved changes, if it changed on disk"),
    ("terminal", "Show the terminal and type into it (or run the command line given)"),
    ("terminal-toggle", "Show or hide the terminal"),
];

/// What the window should do with the terminal, which it owns. Set by the
/// `terminal` commands, and taken by the window when the session comes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalRequest {
    /// Show it (starting a shell if there isn't one) and give it the keys.
    Focus,
    /// Show it and type this command line into the shell, then Enter. The
    /// keys stay with the editor. It's `terminal` with an argument (a code
    /// lens's "Run", say).
    Run(String),
    /// Hide it if it's showing, otherwise show and focus it.
    Toggle,
}

/// Most events and queued commands handled after one action, so plugins that keep
/// triggering each other can't hang the editor.
const MAX_FOLLOW_UPS: usize = 1000;

pub struct Session {
    /// The editor and the registry, lent to plugins during their calls.
    pub(crate) core: Core,
    plugins: PluginHost,
    /// Keys typed so far in an unfinished key sequence.
    pending_keys: Vec<KeyPress>,
    /// A command waiting for a typed character (like `r`).
    awaiting_char: Option<String>,
    /// The `quit` command ran: close the window.
    pub(crate) quit: bool,
    /// A `terminal` command ran; the window acts on it.
    pub(crate) terminal_request: Option<TerminalRequest>,
    /// Output and exits of programs plugins started. The window takes this
    /// once, streams it, and hands the events back through [`Session::deliver`].
    pub(crate) process_events: Option<UnboundedReceiver<ProcessEvent>>,
    /// Parses the buffer for highlighting. `None` if tree-sitter couldn't start.
    syntax: Option<Syntax>,
    /// Where grammars and highlight queries are found.
    languages_dir: std::path::PathBuf,
    /// The config's languages revision `syntax` was built from.
    syntax_revision: u64,
}

/// Editor state before an action, to work out which events it caused.
struct Observed {
    /// Only captured when a plugin listens for buffer changes. Taking it is
    /// cheap (a rope clone); comparing it afterwards is the costly part.
    text: Option<Rope>,
    /// Which buffer was current, and its revision. The revision only goes up
    /// when the text is changed, so if both are the same afterwards the text
    /// is too, and the costly comparison above can be skipped.
    buffer_revision: (crate::plugins::BufferId, u64),
    dots: Vec<Selection>,
    mode: String,
}

impl Session {
    /// A session with the bundled plugins and, if asked, the user's setup:
    /// their config plugin (`config.wasm` in the config directory) and their
    /// other plugins.
    pub async fn start(text: &str, user_plugins: bool) -> Self {
        let config = match user_config_dir().filter(|_| user_plugins) {
            Some(dir) => match std::fs::read(dir.join("config.wasm")) {
                Ok(bytes) => Some(Ok(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => Some(Err(format!("can't read config.wasm: {error}"))),
            },
            None => None,
        };
        Self::start_with(text, user_plugins, config).await
    }

    /// A session with the bundled plugins and this config plugin, as if it
    /// were the user's `config.wasm` (for tests).
    #[cfg(test)]
    pub async fn start_configured(text: &str, config: &[u8]) -> Self {
        Self::start_with(text, false, Some(Ok(config.to_vec()))).await
    }

    async fn start_with(text: &str, user_plugins: bool, config: Option<Result<Vec<u8>, String>>) -> Self {
        let mut core = Core::new(TextEditor::new(text), APP_COMMANDS.to_vec());
        // Before plugins load, so their `init` can already start programs.
        let process_events = core.processes.connect();
        // Compiled plugins are cached for the real app only, so tests don't
        // write to the user's cache folder.
        let cache = user_plugins.then(user_cache_dir).flatten().map(|dir| dir.join("plugins"));
        let mut plugins = PluginHost::new(cache);
        let mut errors = plugins.load_bundled(&mut core).await;
        // The config plugin comes after the bundled plugins, so it can change
        // what they set up, and before the user's others, so it can grant them
        // permissions before they load.
        match config {
            Some(Ok(bytes)) => errors.extend(plugins.load_config(&bytes, &mut core).await.err()),
            Some(Err(error)) => errors.push(error),
            None => {}
        }
        if user_plugins {
            errors.extend(plugins.load_user_plugins(&mut core).await);
        }
        // Every plugin has had its chance to offer the chosen theme.
        errors.extend(core.themes.problem());
        // Grammars and queries are looked for in the user's config directory.
        let languages_dir = user_config_dir().filter(|_| user_plugins).unwrap_or_default();
        let settings = &core.settings;
        let languages = Languages::new(languages_dir.clone(), settings.languages.clone(), &settings.syntax_colors);
        let syntax_revision = settings.syntax_revision;
        let syntax = Syntax::new(languages)
            .inspect_err(|error| errors.push(error.clone()))
            .ok();

        let mut session = Self {
            core,
            plugins,
            pending_keys: Vec::new(),
            awaiting_char: None,
            quit: false,
            terminal_request: None,
            process_events: Some(process_events),
            syntax,
            languages_dir,
            syntax_revision,
        };
        session.core.events.push_back(Event::Startup);
        session.follow_up().await;
        session.expand_trees().await;
        session.update_syntax();
        // Edits plugins made while starting up (like core adding the final
        // newline) don't count as unsaved changes.
        session.core.editor.editor_mut().mark_saved();
        for error in errors {
            session.report(error);
        }
        session
    }

    /// Hand programs' output and exits, and what the user did in panels, to
    /// the plugins they belong to, then run whatever that caused, as after a
    /// key press.
    ///
    /// Unlike other events, these go only to their owner, and edits made while
    /// handling them do cause events: they arrive on their own, like a key
    /// press, rather than as a reaction to something.
    pub async fn deliver(&mut self, events: Vec<External>) {
        for event in events {
            // Clicks are the host's alone: moving the keys, or running a
            // status bar segment's command as if it had been typed.
            if let External::Focus(panel) = event {
                self.core.panels.set_focus(panel);
                continue;
            }
            if let External::Run(command) = &event {
                let before = self.observe();
                self.run_command(command, None).await;
                self.emit_changes(before);
                continue;
            }
            if let External::Timers = event {
                for (owner, name) in self.core.timers.take_due(std::time::Instant::now()) {
                    let before = self.observe();
                    let result = self.plugins.send_event(owner, &mut self.core, &Event::Timer(name)).await;
                    if let Err(error) = result {
                        self.report(error);
                    }
                    self.emit_changes(before);
                }
                continue;
            }
            // A program or panel whose plugin was disabled has no owner.
            let (Some(owner), Some(plugin_event)) = (event.owner(&self.core), event.to_event()) else {
                continue;
            };
            // A closed panel is gone by the time its owner hears of it.
            if let External::Ui(UiEvent {
                panel,
                action: UiAction::Closed,
                ..
            }) = &event
            {
                self.core.panels.remove(*panel);
            }
            let before = self.observe();
            let result = self.plugins.send_event(owner, &mut self.core, &plugin_event).await;
            if let Err(error) = result {
                self.report(error);
            }
            self.emit_changes(before);
            if let External::Process(exited @ ProcessEvent::Exited { .. }) = &event {
                self.core.processes.remove(exited.id());
            }
        }
        self.follow_up().await;
        self.expand_trees().await;
        self.update_syntax();
    }

    /// Handle key presses in order until one asks the window to do something
    /// (quit, or show the terminal). Returns the presses not handled, which now
    /// belong to the window: keys typed after Ctrl-t go to the terminal.
    pub async fn press_all(&mut self, presses: Vec<KeyPress>) -> Vec<KeyPress> {
        let mut presses = presses.into_iter();
        for press in presses.by_ref() {
            self.press(press).await;
            if self.quit || self.terminal_request.is_some() {
                break;
            }
        }
        presses.collect()
    }

    /// Handle a key press, then deliver the events it caused and any commands
    /// plugins queued along the way.
    pub async fn press(&mut self, press: KeyPress) {
        let before = self.observe();
        self.handle_key(press).await;
        self.emit_changes(before);
        self.follow_up().await;
        self.expand_trees().await;
        self.update_syntax();
    }

    /// Reparse after the key's edits (and pick a language if a plugin renamed
    /// the buffer). This runs in the session's task, so off the UI thread.
    fn update_syntax(&mut self) {
        // The config plugin changed the languages or their colors: start
        // again with the new ones.
        let settings = &self.core.settings;
        if settings.syntax_revision != self.syntax_revision {
            self.syntax_revision = settings.syntax_revision;
            let languages = Languages::new(self.languages_dir.clone(), settings.languages.clone(), &settings.syntax_colors);
            match Syntax::new(languages) {
                Ok(syntax) => self.syntax = Some(syntax),
                Err(error) => self.report(error),
            }
        }
        let Some(syntax) = &mut self.syntax else {
            return;
        };
        if let Err(error) = syntax.update(self.core.buffer_id, &mut self.core.editor) {
            self.report(error);
        }
    }

    /// Fill in tree menus: ask plugins for the children of branches a tree
    /// menu needs (it asks when a branch is first highlighted or entered),
    /// repeating until none is waiting. Answers arrive through
    /// `add-tree-nodes` during the plugin's call.
    async fn expand_trees(&mut self) {
        for _ in 0..MAX_FOLLOW_UPS {
            let Some((command, value)) = self.core.panels.take_expand_request() else {
                break;
            };
            let before = self.observe();
            self.run_command(&command, Some(value)).await;
            self.emit_changes(before);
            self.follow_up().await;
        }
    }

    /// Turn a key press into a command, and run it.
    async fn handle_key(&mut self, press: KeyPress) {
        // The box of what can follow lasts until the next key.
        self.core.key_hint = None;
        // A panel with the keys gets them: a menu, or a plugin's own panel.
        if let Some((panel, mode)) = self.core.panels.focused().map(|p| (p.id, p.spec.mode.clone())) {
            self.panel_key(panel, mode, press).await;
            return;
        }

        // Messages and hints last until the next key.
        self.core.editor.editor_mut().clear_message();

        if let Some(command) = self.awaiting_char.take() {
            // Any key that doesn't type a character cancels.
            if let Some(c) = press.typed_char() {
                self.run_command(&command, Some(c.to_string())).await;
            }
            return;
        }

        let mode = self.core.editor.editor().mode().to_string();
        if let Keymap::Run(command, arg) = self.keymap_command(press, &mode) {
            self.run_command(&command, arg).await;
        }
    }

    /// A key for the focused panel. Ctrl-w always moves the keys on. A menu
    /// or tree menu then takes the key itself. Otherwise the panel's mode, if
    /// it has one, gets the key, and whatever that leaves unbound is the
    /// host's: scrolling, `q` to close, Esc back to the editor.
    async fn panel_key(&mut self, panel: PanelId, mode: Option<String>, press: KeyPress) {
        let plain = !press.ctrl && !press.alt;
        if press.ctrl && !press.alt && press.key == EditorKey::Char('w') {
            self.pending_keys.clear();
            self.core.panels.cycle_focus();
            return;
        }
        // A menu or tree menu handles its own keys. Choosing an entry runs
        // the command its plugin named, with the entry's value.
        match self.core.panels.menu_key(panel, press) {
            MenuKey::Chosen(command, value) => return self.run_command(&command, Some(value)).await,
            MenuKey::Handled => return,
            MenuKey::NotAMenu => {}
        }
        if let Some(mode) = mode {
            match self.keymap_command(press, &mode) {
                Keymap::Run(command, arg) => return self.run_command(&command, arg).await,
                Keymap::Pending => return,
                Keymap::Unbound => {}
            }
        }
        /// Lines in a page, for PageUp and PageDown.
        const PAGE: f32 = 20.0;
        let scroll = match press.key {
            EditorKey::Escape => {
                self.core.panels.unfocus();
                return;
            }
            EditorKey::Char('q') if plain => {
                let closed = UiEvent {
                    panel,
                    widget: String::new(),
                    action: UiAction::Closed,
                };
                self.deliver(vec![External::Ui(closed)]).await;
                return;
            }
            EditorKey::Char('j') | EditorKey::Down if plain => Scroll::Lines(1.0),
            EditorKey::Char('k') | EditorKey::Up if plain => Scroll::Lines(-1.0),
            EditorKey::PageDown | EditorKey::Char(' ') if plain => Scroll::Lines(PAGE),
            EditorKey::PageUp => Scroll::Lines(-PAGE),
            EditorKey::Char('g') | EditorKey::Home if plain => Scroll::Top,
            EditorKey::Char('G') | EditorKey::End if plain => Scroll::Bottom,
            _ => return,
        };
        self.core.panels.scroll(panel, scroll);
    }


    /// Look the keys typed so far up in the current mode's keymap. Returns the
    /// command to run, and its argument, once a key completes a binding (or is a
    /// character for the mode's fallback); a key that starts a longer binding
    /// shows what can follow instead.
    fn keymap_command(&mut self, press: KeyPress, mode: &str) -> Keymap {
        self.pending_keys.push(press);
        let chords: Vec<KeyChord> = self.pending_keys.iter().map(|&p| p.into()).collect();
        let registry = &self.core.registry;
        match registry.lookup(mode, &chords) {
            Lookup::Command(command) => {
                self.pending_keys.clear();
                Keymap::Run(command, None)
            }
            Lookup::Prefix => {
                let app = &self.core.app_commands;
                let describe = |name: &str| app.iter().find(|(n, _)| *n == name).map(|(_, d)| d.to_string());
                self.core.key_hint = Some(registry.prefix_options(mode, &chords, describe));
                Keymap::Pending
            }
            Lookup::Unbound => {
                let in_sequence = self.pending_keys.len() > 1;
                self.pending_keys.clear();
                // An unknown key after a prefix just cancels the sequence.
                if in_sequence {
                    return Keymap::Pending;
                }
                // Typing modes send unbound characters to their fallback.
                match (registry.fallback(mode), press.typed_char()) {
                    (Some(fallback), Some(c)) => Keymap::Run(fallback.to_string(), Some(c.to_string())),
                    _ => Keymap::Unbound,
                }
            }
        }
    }

    /// Run a command by name: an app command or a plugin command.
    async fn run_command(&mut self, name: &str, arg: Option<String>) {
        match name {
            "quit" => self.quit = true,
            "panel-focus" => self.core.panels.cycle_focus(),
            "terminal" => {
                self.terminal_request = Some(match arg.filter(|line| !line.trim().is_empty()) {
                    Some(line) => TerminalRequest::Run(line),
                    None => TerminalRequest::Focus,
                })
            }
            "terminal-toggle" => self.terminal_request = Some(TerminalRequest::Toggle),
            "write" => {
                let editor = self.core.editor.editor_mut();
                match write::write_buffer(editor, arg.as_deref()) {
                    Ok(path) => editor.set_message(format!("wrote {path}")),
                    Err(error) => self.report(error),
                }
            }
            "reload" => {
                let editor = self.core.editor.editor_mut();
                let force = arg.as_deref() == Some("!");
                match write::reload_buffer(editor, force) {
                    Ok(true) => {
                        let message = format!("reloaded {}", editor.name());
                        editor.set_message(message);
                    }
                    Ok(false) => editor.set_message("unchanged on disk".to_string()),
                    Err(error) => self.report(error),
                }
            }
            "reload-all" => {
                // Quietly: buffers that aren't files, or have unsaved
                // changes, are skipped.
                let mut reloaded = 0;
                for editor in self.core.all_editors_mut() {
                    let editor = editor.editor_mut();
                    if !editor.is_modified() && write::reload_buffer(editor, false) == Ok(true) {
                        reloaded += 1;
                    }
                }
                if reloaded > 0 {
                    let message = format!("reloaded {reloaded} changed file{}", if reloaded == 1 { "" } else { "s" });
                    self.core.editor.editor_mut().set_message(message);
                }
            }
            _ => {
                let Some(command) = self.core.registry.command(name) else {
                    self.report(format!("no such command: {name}"));
                    return;
                };
                if command.takes_char && arg.is_none() {
                    self.awaiting_char = Some(name.to_string());
                    let hint = format!("{name}: type a character");
                    self.core.editor.editor_mut().set_message(hint);
                    return;
                }
                let plugin = command.plugin;
                let arg = arg.as_deref();
                let result = self.plugins.run_command(plugin, &mut self.core, name, arg).await;
                if let Err(error) = result {
                    self.report(error);
                }
            }
        }
        self.core
            .events
            .push_back(Event::CommandExecuted(name.to_string()));
    }

    fn observe(&self) -> Observed {
        let editor = self.core.editor.editor();
        Observed {
            text: self
                .core
                .registry
                .has_subscribers(EventKind::BufferChanged)
                .then(|| editor.rope().clone()),
            buffer_revision: (self.core.buffer_id, editor.revision()),
            dots: editor.dots().to_vec(),
            mode: editor.mode().to_string(),
        }
    }

    fn emit_changes(&mut self, before: Observed) {
        let editor = self.core.editor.editor();
        let events = &mut self.core.events;
        // Performance: comparing ropes walks the whole text when they're
        // equal, which is the usual case (most keys only move dots). Same
        // buffer and same revision means no edit happened, so skip it. A
        // changed revision still compares, since an edit can put back the
        // same text (undo), which isn't a change.
        let untouched = before.buffer_revision == (self.core.buffer_id, editor.revision());
        if !untouched && before.text.is_some_and(|text| text != *editor.rope()) {
            events.push_back(Event::BufferChanged);
        }
        if editor.dots() != before.dots {
            events.push_back(Event::SelectionChanged(editor.selection().into()));
        }
        if editor.mode() != before.mode {
            events.push_back(Event::ModeChanged(editor.mode().to_string()));
        }
    }

    /// Deliver queued events and run queued commands until both queues are empty.
    /// Edits made by event hooks don't cause further events; queued commands do.
    async fn follow_up(&mut self) {
        for _ in 0..MAX_FOLLOW_UPS {
            if let Some(event) = self.core.events.pop_front() {
                self.dispatch(&event).await;
            } else if let Some((name, arg)) = self.core.queued_commands.pop_front() {
                let before = self.observe();
                self.run_command(&name, arg).await;
                self.emit_changes(before);
            } else {
                return;
            }
        }
        self.core.events.clear();
        self.core.queued_commands.clear();
        self.report(format!(
            "stopped after {MAX_FOLLOW_UPS} plugin events and commands; a plugin may be looping"
        ));
    }

    async fn dispatch(&mut self, event: &Event) {
        // Plugins handling an event see a syntax tree that matches the text,
        // for their `syntax.captures` queries.
        self.update_syntax();
        let kind = match event {
            Event::Startup => EventKind::Startup,
            Event::BufferChanged => EventKind::BufferChanged,
            Event::SelectionChanged(_) => EventKind::SelectionChanged,
            Event::ModeChanged(_) => EventKind::ModeChanged,
            Event::CommandExecuted(_) => EventKind::CommandExecuted,
            // These go only to their owner, by `deliver`, never here.
            Event::ProcessOutput(_) | Event::ProcessExited(_) | Event::Ui(_) | Event::Timer(_) => return,
        };
        for plugin in self.core.registry.subscribers(kind) {
            if let Err(error) = self.plugins.send_event(plugin, &mut self.core, event).await {
                self.report(error);
            }
        }
    }

    fn report(&mut self, error: String) {
        eprintln!("{error}");
        self.core.editor.editor_mut().set_message(error);
    }
}

/// What a key means in a keymap.
enum Keymap {
    /// Run this command (with this argument).
    Run(String, Option<String>),
    /// Used up: part of a longer binding, or the end of a sequence that went
    /// nowhere.
    Pending,
    /// Not bound to anything.
    Unbound,
}
