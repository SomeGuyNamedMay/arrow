//! The host side of the WIT interfaces: what plugins call to read and change
//! the editor, register commands and bindings, and open menus.

use wasmtime::component::ResourceTable;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

use super::registry::PluginCommand;
use super::panels::{Content, tree_node};
use super::processes::Spawn;
use super::{
    Core, EventKind, Programs, host_config, host_decorations, host_editor, host_panels, host_process,
    host_registry, host_status, host_syntax, host_themes, host_ui, types,
};
use crate::components::text_editor::Selection;

/// A plugin store's data. `core` is only present during a call.
pub struct HostState {
    pub(super) core: Option<Core>,
    /// This plugin's index.
    pub(super) plugin: usize,
    /// Epoch ticks the current call may still run for.
    pub(super) ticks_left: u64,
    /// Programs this plugin may start.
    pub(super) programs: Programs,
    pub(super) wasi: WasiCtx,
    pub(super) table: ResourceTable,
}

impl HostState {
    fn core(&mut self) -> &mut Core {
        self.core
            .as_mut()
            .expect("plugins only run while the host has lent them the core")
    }
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl From<Selection> for types::Selection {
    fn from(selection: Selection) -> Self {
        types::Selection {
            anchor: selection.anchor as u32,
            cursor: selection.cursor as u32,
        }
    }
}

impl From<types::Selection> for Selection {
    fn from(selection: types::Selection) -> Self {
        Selection {
            anchor: selection.anchor as usize,
            cursor: selection.cursor as usize,
        }
    }
}

impl types::Host for HostState {}

impl host_editor::Host for HostState {
    fn len(&mut self) -> u32 {
        self.core().editor.editor().len() as u32
    }

    fn char_at(&mut self, index: u32) -> Option<char> {
        self.core().editor.editor().char_at(index as usize)
    }

    fn slice(&mut self, start: u32, end: u32) -> String {
        self.core().editor.editor().slice(start as usize, end as usize)
    }

    fn get_selection(&mut self) -> types::Selection {
        self.core().editor.editor().selection().into()
    }

    fn set_selection(&mut self, selection: types::Selection) {
        self.core().editor.editor_mut().set_selection(selection.into());
    }

    fn get_dots(&mut self) -> Vec<types::Selection> {
        let dots = self.core().editor.editor().dots();
        dots.iter().map(|&dot| dot.into()).collect()
    }

    fn set_dots(&mut self, dots: Vec<types::Selection>) {
        let dots: Vec<Selection> = dots.into_iter().map(Selection::from).collect();
        self.core().editor.editor_mut().set_dots(&dots);
    }

    fn get_dot(&mut self, index: u32) -> Option<types::Selection> {
        self.core().editor.editor().dot(index as usize).map(Into::into)
    }

    fn set_dot(&mut self, index: u32, selection: types::Selection) {
        self.core()
            .editor
            .editor_mut()
            .set_dot(index as usize, selection.into());
    }

    fn replace(&mut self, start: u32, end: u32, text: String) {
        self.core()
            .editor
            .editor_mut()
            .replace(start as usize, end as usize, &text);
    }

    fn edit(&mut self, start: u32, end: u32, text: String) {
        self.core()
            .editor
            .editor_mut()
            .replace_shifting(start as usize, end as usize, &text);
    }

    fn line_start(&mut self, index: u32) -> u32 {
        self.core().editor.editor().line_start_of(index as usize) as u32
    }

    fn line_end(&mut self, index: u32) -> u32 {
        self.core().editor.editor().line_end_of(index as usize) as u32
    }

    fn line_index(&mut self, index: u32) -> u32 {
        self.core().editor.editor().line_index(index as usize) as u32
    }

    fn take_snapshot(&mut self) -> u32 {
        self.core().take_snapshot()
    }

    fn restore_snapshot(&mut self, id: u32) -> bool {
        self.core().restore_snapshot(id)
    }

    fn changed_since(&mut self, id: u32) -> bool {
        self.core().changed_since(id)
    }

    fn drop_snapshot(&mut self, id: u32) {
        self.core().drop_snapshot(id);
    }

    fn open_buffer(&mut self, name: String, text: String) -> u32 {
        self.core().open_buffer(&name, &text)
    }

    fn switch_buffer(&mut self, id: u32) -> bool {
        self.core().switch_buffer(id)
    }

    fn close_buffer(&mut self, id: u32) -> Result<(), String> {
        self.core().close_buffer(id)
    }

    fn create_buffer(&mut self, name: String, text: String) -> u32 {
        self.core().create_buffer(&name, &text)
    }

    fn set_buffer_text(&mut self, id: u32, text: String) -> bool {
        self.core().set_buffer_text(id, &text)
    }

    fn get_buffer_id(&mut self) -> u32 {
        self.core().buffer_id
    }

    fn list_buffers(&mut self) -> Vec<types::BufferInfo> {
        self.core()
            .buffers()
            .into_iter()
            .map(|buffer| types::BufferInfo {
                id: buffer.id,
                name: buffer.name,
                current: buffer.current,
                len: buffer.len as u32,
                modified: buffer.modified,
            })
            .collect()
    }

    fn get_mode(&mut self) -> String {
        self.core().editor.editor().mode().to_string()
    }

    fn get_buffer_name(&mut self) -> String {
        self.core().editor.editor().name().to_string()
    }

    fn working_dir(&mut self) -> String {
        std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn set_buffer_name(&mut self, name: String) {
        self.core().editor.editor_mut().set_name(name);
    }

    fn set_mode(&mut self, mode: String) -> Result<(), String> {
        let core = self.core();
        if !core.registry.has_mode(&mode) {
            return Err(format!("no such mode: {mode}"));
        }
        let inserting = core.registry.fallback(&mode).is_some();
        core.editor.editor_mut().set_mode(&mode, inserting);
        Ok(())
    }

    fn message(&mut self, text: String) {
        self.core().editor.editor_mut().set_message(text);
    }

    fn run_command(&mut self, name: String, arg: Option<String>) -> bool {
        // Always queued: running another plugin's command now could call back into
        // the plugin that is still running, which components don't allow.
        let core = self.core();
        let exists = core.is_command(&name);
        if exists {
            core.queued_commands.push_back((name, arg));
        }
        exists
    }
}

impl host_ui::Host for HostState {
    fn open_tree_menu(&mut self, menu: types::TreeMenu) {
        let plugin = self.plugin;
        let title = menu.title.clone();
        self.core().panels.open_slot(plugin, title, Content::tree(menu));
    }

    fn add_tree_nodes(&mut self, parent: Option<String>, nodes: Vec<types::TreeNode>) {
        let plugin = self.plugin;
        let nodes = nodes.into_iter().map(tree_node).collect();
        self.core().panels.add_tree_nodes(plugin, parent, nodes);
    }

    fn open_menu(&mut self, menu: types::Menu) {
        let plugin = self.plugin;
        let title = menu.prompt.clone();
        self.core().panels.open_slot(plugin, title, Content::menu(menu));
    }
}

impl host_registry::Host for HostState {
    fn define_mode(&mut self, name: String, fallback: Option<String>) {
        self.core().registry.define_mode(name, fallback);
    }

    fn register_command(&mut self, name: String, description: String, takes_char: bool) {
        let plugin = self.plugin;
        let command = PluginCommand {
            plugin,
            description,
            takes_char,
        };
        self.core().registry.register_command(name, command);
    }

    fn bind_key(&mut self, mode: String, keys: String, command: String) -> Result<(), String> {
        let registry = &mut self.core().registry;
        if !registry.has_mode(&mode) {
            return Err(format!("no such mode: {mode}"));
        }
        registry.bind_key(&mode, &keys, &command)
    }

    fn name_prefix(&mut self, mode: String, keys: String, label: String) -> Result<(), String> {
        self.core().registry.name_prefix(mode, &keys, label)
    }

    fn subscribe(&mut self, event: EventKind) {
        let plugin = self.plugin;
        self.core().registry.subscribe(plugin, event);
    }

    fn set_timer(&mut self, name: String, ms: u32) {
        let plugin = self.plugin;
        let wait = std::time::Duration::from_millis(ms.into());
        self.core().timers.set(plugin, name, wait);
    }

    fn cancel_timer(&mut self, name: String) {
        let plugin = self.plugin;
        self.core().timers.cancel(plugin, &name);
    }

    fn list_commands(&mut self) -> Vec<types::CommandInfo> {
        self.core().list_commands()
    }

    fn list_bindings(&mut self) -> Vec<types::BindingInfo> {
        self.core()
            .registry
            .bindings()
            .map(|(mode, keys, command)| types::BindingInfo {
                mode: mode.to_string(),
                keys,
                command: command.to_string(),
            })
            .collect()
    }
}

impl host_process::Host for HostState {
    fn spawn(&mut self, command: host_process::Command) -> Result<u32, String> {
        let (plugin, programs) = (self.plugin, self.programs.clone());
        let spawn = Spawn {
            program: command.program,
            args: command.args,
            cwd: command.cwd,
            env: command.env,
        };
        self.core().processes.spawn(plugin, &programs, spawn)
    }

    fn write(&mut self, id: u32, data: Vec<u8>) -> Result<(), String> {
        let plugin = self.plugin;
        self.core().processes.write(plugin, id, data)
    }

    fn close_stdin(&mut self, id: u32) {
        let plugin = self.plugin;
        self.core().processes.close_stdin(plugin, id);
    }

    fn kill(&mut self, id: u32) {
        let plugin = self.plugin;
        self.core().processes.kill(plugin, id);
    }
}

impl host_panels::Host for HostState {
    fn open_panel(&mut self, spec: types::PanelSpec, content: types::PanelContent) -> u32 {
        let plugin = self.plugin;
        match self.core().panels.open(plugin, spec, Content::from_wit(content)) {
            Ok(id) => id,
            Err(error) => {
                // The WIT gives no error here; say why, and hand back an id
                // that matches no panel, so later calls just do nothing.
                self.core().editor.editor_mut().set_message(error);
                0
            }
        }
    }

    fn set_panel_content(&mut self, panel: u32, content: types::PanelContent) -> bool {
        let plugin = self.plugin;
        self.core().panels.set_content(plugin, panel, Content::from_wit(content))
    }

    fn focus_panel(&mut self, panel: Option<u32>) {
        let plugin = self.plugin;
        self.core().panels.focus(plugin, panel);
    }

    fn focus_input(&mut self, panel: u32, widget: String) -> bool {
        let plugin = self.plugin;
        self.core().panels.focus_input(plugin, panel, widget)
    }

    fn close_panel(&mut self, panel: u32) {
        let plugin = self.plugin;
        self.core().panels.close(plugin, panel);
    }
}

impl host_status::Host for HostState {
    fn set_segment(&mut self, segment: super::Segment) {
        let plugin = self.plugin;
        let core = self.core();
        let name = core.registry.plugin_name(plugin).to_string();
        if let Err(error) = core.status.set(plugin, &name, segment) {
            core.editor.editor_mut().set_message(error);
        }
    }

    fn remove_segment(&mut self, id: String) {
        let plugin = self.plugin;
        self.core().status.remove(plugin, &id);
    }
}

impl HostState {
    /// The core, if this is the config plugin; otherwise the error to give.
    fn config_core(&mut self) -> Result<&mut Core, String> {
        let plugin = self.plugin;
        let core = self.core();
        if core.config_plugin == Some(plugin) {
            Ok(core)
        } else {
            Err("only the config plugin (config.wasm) can change settings".to_string())
        }
    }
}

fn color(rgb: types::Rgb) -> iced::Color {
    iced::Color::from_rgb8(rgb.r, rgb.g, rgb.b)
}

impl host_config::Host for HostState {
    fn add_language(&mut self, language: host_config::Language) -> Result<(), String> {
        if language.name.is_empty() {
            return Err("a language needs a name".to_string());
        }
        self.config_core()?.settings.add_language(crate::syntax::LanguageConfig {
            name: language.name,
            extensions: language.extensions,
            grammar: language.grammar,
            highlights: language.highlights.map(Into::into),
        });
        Ok(())
    }

    fn use_theme(&mut self, name: String) -> Result<(), String> {
        if name.is_empty() {
            return Err("a theme needs a name".to_string());
        }
        self.config_core()?.themes.choose(name);
        Ok(())
    }

    fn set_terminal(&mut self, settings: host_config::TerminalSettings) -> Result<(), String> {
        let core = self.config_core()?;
        core.settings.set_terminal(settings.shell, settings.args, settings.rows);
        Ok(())
    }

    fn set_status_layout(&mut self, left: Vec<String>, right: Vec<String>, hide: Vec<String>) -> Result<(), String> {
        self.config_core()?.status.layout = crate::plugins::StatusLayout { left, right, hide };
        Ok(())
    }

    fn allow_programs(&mut self, plugin: String, programs: Vec<String>) -> Result<(), String> {
        let core = self.config_core()?;
        core.settings.allow_programs(plugin, Programs::from_list(programs));
        Ok(())
    }
}

impl host_decorations::Host for HostState {
    fn set_layer(
        &mut self,
        layer: String,
        decorations: Vec<host_decorations::Decoration>,
        lines: Vec<host_decorations::LineStyle>,
    ) {
        use crate::components::text_editor::{Decoration, LineStyle, LineText, Look, Reveal};
        let decorations = decorations
            .into_iter()
            .map(|d| Decoration {
                start: d.start as usize,
                end: d.end as usize,
                look: Look {
                    role: d.role,
                    bold: d.bold,
                    italic: d.italic,
                    underline: d.underline,
                    strikethrough: d.strikethrough,
                    code_background: d.code_background,
                },
                conceal: d.conceal,
                pad: d.pad,
                reveal: match d.reveal {
                    host_decorations::Reveal::Never => Reveal::Never,
                    host_decorations::Reveal::CursorLine => Reveal::CursorLine,
                    host_decorations::Reveal::Dot => Reveal::Dot,
                },
            })
            .collect();
        let lines = lines
            .into_iter()
            .map(|l| {
                let text = |t: host_decorations::LineText| LineText { text: t.text, role: t.role };
                LineStyle {
                    at: l.at as usize,
                    scale: l.scale,
                    code_background: l.code_background,
                    sign: l.sign.map(text),
                    after: l.after.map(text),
                }
            })
            .collect();
        let owner = self.plugin;
        let editor = self.core().editor.editor_mut();
        let len = editor.len();
        editor.decorations_mut().set(owner, &layer, decorations, lines, len);
    }

    fn clear_layer(&mut self, layer: String) {
        let owner = self.plugin;
        self.core().editor.editor_mut().decorations_mut().clear(owner, &layer);
    }
}

impl host_syntax::Host for HostState {
    fn language(&mut self) -> Option<String> {
        Some(self.core().editor.syntax_tree()?.language.clone())
    }

    fn node_covering(&mut self, start: u32, end: u32, bigger: bool) -> Result<Option<host_syntax::Node>, String> {
        let core = self.core();
        let Some(tree) = current_tree(&core.editor)? else {
            return Ok(None);
        };
        let rope = core.editor.editor().rope();
        Ok(tree.node_covering(rope, start as usize..end as usize, bigger).map(wit_node))
    }

    fn node_children(&mut self, start: u32, end: u32) -> Result<Vec<host_syntax::Node>, String> {
        let core = self.core();
        let Some(tree) = current_tree(&core.editor)? else {
            return Ok(Vec::new());
        };
        let rope = core.editor.editor().rope();
        Ok(tree.node_children(rope, start as usize..end as usize).into_iter().map(wit_node).collect())
    }

    fn captures(
        &mut self,
        query: host_syntax::Query,
        start: u32,
        end: u32,
    ) -> Result<Vec<host_syntax::Capture>, String> {
        let core = self.core();
        let Some(tree) = current_tree(&core.editor)? else {
            return Ok(Vec::new());
        };
        let editor = core.editor.editor();
        let source = match &query {
            host_syntax::Query::File(name) => crate::syntax::QuerySource::File(name),
            host_syntax::Query::Text(text) => crate::syntax::QuerySource::Text(text),
        };
        let captures = core.queries.captures(tree, editor.rope(), source, start as usize..end as usize)?;
        Ok(captures
            .into_iter()
            .map(|c| host_syntax::Capture {
                name: c.name,
                start: c.start as u32,
                end: c.end as u32,
                properties: c.properties,
            })
            .collect())
    }
}

/// The current buffer's syntax tree, if it has one. An error if the text has
/// moved on since it was parsed, so no answer is about the wrong text.
fn current_tree(editor: &crate::components::text_editor::TextEditor) -> Result<Option<&crate::syntax::SyntaxTree>, String> {
    let Some(tree) = editor.syntax_tree() else {
        return Ok(None);
    };
    if tree.revision != editor.editor().revision() {
        return Err("the syntax tree is behind the text: ask from an event, after the host reparses".to_string());
    }
    Ok(Some(tree))
}

fn wit_node(node: crate::syntax::NodeSpan) -> host_syntax::Node {
    host_syntax::Node { start: node.start as u32, end: node.end as u32, kind: node.kind }
}

impl host_themes::Host for HostState {
    fn add_theme(&mut self, theme: host_themes::Theme) -> Result<(), String> {
        let pairs = |list: Vec<(String, types::Rgb)>| -> Vec<(String, iced::Color)> {
            list.into_iter().map(|(name, rgb)| (name, color(rgb))).collect()
        };
        let colors = pairs(theme.colors);
        // A typo in a slot name would otherwise just do nothing.
        if let Some((slot, _)) = colors.iter().find(|(slot, _)| !crate::theme::SLOTS.contains(&slot.as_str())) {
            return Err(format!("no color slot `{slot}`; see `color-slots`"));
        }
        let owner = self.plugin;
        self.core().themes.add(
            theme.name,
            crate::plugins::themes::Theme {
                owner,
                base: theme.base,
                colors,
                syntax: pairs(theme.syntax),
            },
        )
    }

    fn list_themes(&mut self) -> Vec<String> {
        self.core().themes.names().map(str::to_string).collect()
    }

    fn color_slots(&mut self) -> Vec<String> {
        crate::theme::SLOTS.iter().map(|slot| slot.to_string()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin's host state, as plugin `plugin`, with `config` as the config
    /// plugin.
    fn as_plugin(plugin: usize, config: Option<usize>) -> HostState {
        let mut core = Core::default();
        core.config_plugin = config;
        HostState {
            core: Some(core),
            plugin,
            ticks_left: 0,
            programs: Programs::None,
            wasi: WasiCtx::builder().build(),
            table: ResourceTable::new(),
        }
    }

    #[test]
    fn only_the_config_plugin_may_change_settings() {
        use host_config::Host;
        let grant = |state: &mut HostState| state.allow_programs("x".into(), vec!["*".into()]);

        let mut other = as_plugin(1, Some(0));
        let error = grant(&mut other).unwrap_err();
        assert!(error.contains("only the config plugin"), "{error}");
        let mut no_config = as_plugin(0, None);
        assert!(grant(&mut no_config).is_err(), "nor anyone, without a config plugin");

        let mut config = as_plugin(0, Some(0));
        grant(&mut config).unwrap();
        assert!(config.core().settings.permissions["x"].allows("anything"));
        // Anyone may offer a theme, though; only the config plugin picks one.
        use host_themes::Host as _;
        assert!(!other.color_slots().is_empty());
        let theme = |colors: Vec<(String, types::Rgb)>| host_themes::Theme {
            name: "mine".into(),
            base: None,
            colors,
            syntax: Vec::new(),
        };
        let red = types::Rgb { r: 255, g: 0, b: 0 };
        let error = other.add_theme(theme(vec![("editor.bakground".into(), red)])).unwrap_err();
        assert!(error.contains("editor.bakground"), "{error}");
        other.add_theme(theme(vec![("editor.dot".into(), red)])).unwrap();
        assert_eq!(other.list_themes(), ["mine"]);
        assert!(other.use_theme("mine".into()).is_err());
        config.use_theme("mine".into()).unwrap();
    }
}
