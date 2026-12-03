//! The window: hands key presses to the session, asynchronously, lays out
//! plugins' panels around the editor, and owns the terminal under it all.

use std::collections::{HashMap, VecDeque};

use iced::widget::operation::{self, AbsoluteOffset, RelativeOffset};
use iced::widget::{Column, Row, column, container, mouse_area, rule};
use iced::{Element, Fill, FillPortion, Subscription, Task, keyboard};
use ropey::Rope;

use crate::components::keys::{self, KeyPress};
use crate::components::panel::{self, Areas, PanelMessage, Typed};
use crate::components::status_bar;
use crate::components::text_editor::TextEditor;
use crate::config::user_config_dir;
use crate::plugins::ui_types::Placement;
use crate::plugins::{BufferId, External, KeyHint, PanelId, Panels, ProcessEvent, Scroll, Status, UiAction, UiEvent};
use crate::session::{Session, TerminalRequest};
use crate::terminal::{self, Panel, Started, TerminalConfig};

/// Shown while plugins load, and the scratch buffer's text afterwards.
const WELCOME: &str = "\
Welcome to Arrow, a Kakoune-style editor.

Editing happens at dots: cursors that are also selections. . adds a dot on the
line below the newest one, and , removes the oldest. Every command below acts at
every dot.

The keyboard is split by job: your right hand selects, your left changes mode.
Right: h j k l move, u i o select words (back, end, next), ' selects a line,
\" selects all, m starts a goto (mh line start, mk top...). Uppercase (H J K L
U I O) extends a dot instead of moving it.
Left: f or a enters insert mode (F A at the line's ends, e E on a new line),
s changes, v enters ast mode, and Esc returns to normal mode.
d deletes, y yanks, p pastes, z undoes, Z redoes.

Press : or Alt-x for the command menu. Type to filter, arrows or Ctrl-n/p to
choose, Tab to complete, Enter to run, Esc to close.

All of the above, the command menu included, comes from the bundled core plugin.
The menu itself is generic: any plugin can open one. The text-tools plugin adds
:sort-lines (Alt-s), :duplicate-line, :count-words and :plugin-stats.

Space opens the files (f), buffers (b, k to close), the terminal (t), the code lens (l) and
Claude (i).
";

/// The iced application. Editing runs asynchronously: each batch of key presses
/// is handled by a [`Task`] that owns the [`Session`] while plugins run, and
/// hands it back when they're done. Meanwhile the window keeps drawing the last
/// [`Frame`] and queues further keys, so a slow plugin never blocks the UI and
/// keys are still handled in the order they were pressed.
pub struct App {
    /// The editor and its plugins. `None` while a task has them.
    session: Option<Box<Session>>,
    /// What the session looked like when it left, drawn until it returns.
    frame: Frame,
    /// Keys waiting their turn: for the session while it is busy, or for the
    /// terminal once a batch has handed it the keys.
    inbox: VecDeque<KeyPress>,
    /// Output from programs plugins started, and what the user did in panels,
    /// waiting for the session to be free. Delivered in a batch, whoever has
    /// the keys.
    outputs: Vec<External>,
    /// What the user has typed into panels' text boxes. It's kept here, not in
    /// the session, so typing shows at once even while plugins are busy.
    typed: Typed,
    /// Panels' text areas, kept here for the same reason.
    areas: Areas,
    /// The terminal under the status bar. It lives here rather than in the
    /// session so it keeps running, and drawing, while plugins work.
    terminal: Panel,
    /// The config's terminal settings revision the terminal has.
    terminal_revision: u64,
    /// When the window will next wake for plugins' timers, if it's waiting.
    timer_wake: Option<std::time::Instant>,
}

pub enum Message {
    Key(KeyPress),
    /// A task finished with the session, with the key presses it left
    /// unhandled (those after a `terminal` command).
    Done(Box<Session>, Vec<KeyPress>),
    /// Something the shell with this generation reported.
    Terminal(u64, terminal::Event),
    /// A program a plugin started wrote something, or exited.
    Process(ProcessEvent),
    /// The user did something in a plugin's panel.
    Ui(UiEvent),
    /// The user clicked a panel (to give it the keys) or the editor (to take
    /// them back).
    Focus(Option<PanelId>),
    /// The user clicked a status bar segment with this command.
    Run(String),
    /// Typing in a panel's text area, or sending its text.
    Area(PanelMessage),
    /// A plugin's timer may be due.
    Tick,
}

/// What the editor-and-panels layout reports. Its own type because iced's
/// buttons and mouse areas need messages they can clone, which [`Message`]
/// can't be (it carries the session); [`App::view`] maps it into `Message`.
#[derive(Debug, Clone)]
enum Layout {
    Ui(UiEvent),
    Focus(Option<PanelId>),
    Run(String),
    Area(PanelMessage),
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Message::Key(press) => f.debug_tuple("Key").field(press).finish(),
            Message::Done(_, rest) => f.debug_tuple("Done").field(rest).finish(),
            Message::Terminal(generation, _) => f.debug_tuple("Terminal").field(generation).finish(),
            Message::Process(event) => f.debug_tuple("Process").field(&event.id()).finish(),
            Message::Ui(event) => f.debug_tuple("Ui").field(event).finish(),
            Message::Focus(panel) => f.debug_tuple("Focus").field(panel).finish(),
            Message::Run(command) => f.debug_tuple("Run").field(command).finish(),
            Message::Area(_) => f.debug_tuple("Area").finish(),
            Message::Tick => f.write_str("Tick"),
        }
    }
}

/// A copy of everything the view draws. Cheap to take, because the text is a
/// rope whose clones share their storage.
struct Frame {
    editor: TextEditor,
    /// For the status bar.
    status: Status,
    buffer_id: BufferId,
    /// Menus included: they're panels too.
    panels: Panels,
    /// The text of each buffer a panel shows.
    panel_buffers: HashMap<BufferId, Rope>,
    /// What can follow the keys typed so far.
    key_hint: Option<KeyHint>,
}

impl Frame {
    fn of(session: &Session) -> Self {
        let core = &session.core;
        let panel_buffers = core
            .panels
            .iter()
            .filter_map(|p| p.buffer())
            .filter_map(|id| Some((id, core.buffer_text(id)?.clone())))
            .collect();
        Self {
            editor: core.editor.clone(),
            status: core.status.clone(),
            buffer_id: core.buffer_id,
            panels: core.panels.clone(),
            panel_buffers,
            key_hint: core.key_hint.clone(),
        }
    }
}

impl App {
    /// Start with the welcome text on screen while plugins load in the background.
    pub fn new() -> (Self, Task<Message>) {
        // The terminal's history is kept in the config directory. Its shell
        // and height come later, from the config plugin.
        let terminal_config = match user_config_dir() {
            Some(dir) => TerminalConfig::default().with_transcript_in(&dir),
            None => TerminalConfig::default(),
        };
        // Until the session arrives, keys wait in the inbox. Say so, so the
        // editor doesn't look like it's ignoring them.
        let mut editor = TextEditor::new(WELCOME);
        editor.editor_mut().set_message("loading plugins…".to_string());
        let app = Self {
            session: None,
            frame: Frame {
                editor,
                status: Status::default(),
                buffer_id: 0,
                panels: Panels::default(),
                panel_buffers: HashMap::new(),
                key_hint: None,
            },
            inbox: VecDeque::new(),
            outputs: Vec::new(),
            typed: Typed::new(),
            areas: Areas::new(),
            terminal: Panel::new(terminal_config),
            terminal_revision: 0,
            timer_wake: None,
        };
        let start = Task::perform(Session::start(WELCOME, true), |session| {
            Message::Done(Box::new(session), Vec::new())
        });
        (app, start)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let mut tasks = Vec::new();
        match message {
            Message::Key(press) => self.inbox.push_back(press),
            Message::Done(mut session, rest) => {
                if session.quit {
                    return iced::exit();
                }
                let request = session.terminal_request.take();
                // New terminal settings from the config plugin.
                let settings = &session.core.settings;
                if settings.terminal_revision != self.terminal_revision {
                    self.terminal_revision = settings.terminal_revision;
                    self.terminal.set_config(settings.terminal.clone());
                }
                // Scrolling the focused panel asked for, done by iced.
                for (id, scroll) in session.core.panels.take_scrolls() {
                    tasks.push(scroll_task(id, scroll));
                }
                // Wake for the next timer, unless already waking by then.
                if let Some(due) = session.core.timers.next()
                    && self.timer_wake.is_none_or(|wake| due < wake)
                {
                    self.timer_wake = Some(due);
                    tasks.push(wake_at(due));
                }
                // Text areas follow their panels; then the cursor goes where
                // plugins asked.
                panel::sync_areas(&mut self.areas, &session.core.panels);
                for (id, widget) in session.core.panels.take_input_focus() {
                    tasks.push(operation::focus(panel::input_id(id, &widget)));
                }
                // The first time: stream programs' output in as messages.
                if let Some(events) = session.process_events.take() {
                    tasks.push(Task::run(events, Message::Process));
                }
                self.session = Some(session);
                // Keys after the request come next, before any typed since.
                for press in rest.into_iter().rev() {
                    self.inbox.push_front(press);
                }
                let started = match request {
                    Some(TerminalRequest::Focus) => self.terminal.focus(),
                    Some(TerminalRequest::Toggle) => self.terminal.toggle(),
                    Some(TerminalRequest::Run(line)) => self.terminal.run(&line),
                    None => None,
                };
                tasks.push(stream(started));
            }
            Message::Terminal(generation, event) => self.terminal.handle(generation, event),
            Message::Process(event) => self.outputs.push(External::Process(event)),
            Message::Ui(event) => {
                if let UiAction::InputChanged(text) = &event.action {
                    let revision = self.panels().get(event.panel).map_or(0, |p| p.revision);
                    let key = (event.panel, event.widget.clone());
                    self.typed.insert(key, (revision, text.clone()));
                }
                self.outputs.push(External::Ui(event));
            }
            // Only a change of focus needs the session; most clicks in the
            // editor, with no panel focused, change nothing.
            Message::Focus(panel) => {
                if self.panels().focused_id() != panel {
                    self.outputs.push(External::Focus(panel));
                }
            }
            Message::Run(command) => self.outputs.push(External::Run(command)),
            Message::Area(PanelMessage::Edit(id, widget, action)) => {
                if let Some(area) = self.areas.get_mut(&(id, widget)) {
                    area.content.perform(action);
                }
            }
            Message::Area(PanelMessage::Submit(id, widget)) => {
                if let Some(area) = self.areas.get_mut(&(id, widget.clone())) {
                    let text = area.content.text();
                    area.content = iced::widget::text_editor::Content::new();
                    // The box is empty now, so forget the plugin's last value
                    // too. Otherwise a plugin putting the same text back (the
                    // git commit message, kept after a failed commit) wouldn't
                    // count as a change, and the box would stay empty.
                    area.value = String::new();
                    let submitted = UiEvent {
                        panel: id,
                        widget,
                        action: UiAction::Submitted(text),
                    };
                    self.outputs.push(External::Ui(submitted));
                }
            }
            Message::Area(PanelMessage::Ui(event)) => return self.update(Message::Ui(event)),
            Message::Tick => {
                self.timer_wake = None;
                if !self.outputs.iter().any(|o| matches!(o, External::Timers)) {
                    self.outputs.push(External::Timers);
                }
            }
        }
        tasks.push(self.pump());
        self.terminal.sync_size();
        Task::batch(tasks)
    }

    /// Hand waiting keys to whoever has them: the terminal, one by one, while
    /// it has focus, then the session, as a batch.
    fn pump(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        while self.terminal.focused() {
            let Some(press) = self.inbox.pop_front() else {
                break;
            };
            tasks.push(stream(self.terminal.press(press)));
        }
        // Programs' output goes to the session even while the terminal has
        // the keys; the keys themselves only when it doesn't.
        let keys = !self.terminal.focused();
        tasks.push(self.dispatch(keys));
        Task::batch(tasks)
    }

    /// If the session is free and something is waiting for it (programs'
    /// output, and keys if `keys`), send it all in one task.
    fn dispatch(&mut self, keys: bool) -> Task<Message> {
        let presses_waiting = keys && !self.inbox.is_empty();
        if !presses_waiting && self.outputs.is_empty() {
            return Task::none();
        }
        let Some(mut session) = self.session.take() else {
            // Busy: they go with the next batch.
            return Task::none();
        };
        self.frame = Frame::of(&session);
        let outputs = std::mem::take(&mut self.outputs);
        let presses: Vec<KeyPress> = if keys { self.inbox.drain(..).collect() } else { Vec::new() };
        Task::perform(
            async move {
                if !outputs.is_empty() {
                    session.deliver(outputs).await;
                }
                let rest = session.press_all(presses).await;
                (session, rest)
            },
            |(session, rest)| Message::Done(session, rest),
        )
    }

    /// The panels as they stand: the session's, or the frame's while it's away.
    fn panels(&self) -> &Panels {
        match &self.session {
            Some(session) => &session.core.panels,
            None => &self.frame.panels,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let main = match &self.session {
            Some(session) => {
                let core = &session.core;
                let editor = editor_area(&core.editor, &core.status, core.buffer_id);
                let core = &session.core;
                with_panels(editor, &core.panels, |id| core.buffer_text(id), &self.typed, &self.areas)
            }
            None => {
                let frame = &self.frame;
                let editor = editor_area(&frame.editor, &frame.status, frame.buffer_id);
                with_panels(editor, &frame.panels, |id| frame.panel_buffers.get(&id), &self.typed, &self.areas)
            }
        };
        // The box of what can follow an unfinished key sequence, over the
        // bottom right of the editor, just above the status bar.
        let key_hint = match &self.session {
            Some(session) => session.core.key_hint.as_ref(),
            None => self.frame.key_hint.as_ref(),
        };
        let main = match key_hint {
            Some(hint) => {
                let boxed = container(crate::components::key_hint::view(hint))
                    .width(Fill)
                    .height(Fill)
                    .align_x(iced::alignment::Horizontal::Right)
                    .align_y(iced::alignment::Vertical::Bottom)
                    .padding(iced::Padding { top: 0.0, right: 16.0, bottom: 28.0, left: 0.0 });
                iced::widget::stack![main, boxed].into()
            }
            None => main,
        };
        let main = main.map(|layout| match layout {
            Layout::Ui(event) => Message::Ui(event),
            Layout::Focus(panel) => Message::Focus(panel),
            Layout::Run(command) => Message::Run(command),
            Layout::Area(message) => Message::Area(message),
        });
        match self.terminal.view() {
            Some(terminal) => column![main, terminal].into(),
            None => main,
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        keyboard::listen().filter_map(key_message)
    }
}

/// The editor's text with the status bar under it.
fn editor_area<'a>(editor: &'a TextEditor, status: &'a Status, buffer: BufferId) -> Element<'a, Layout> {
    column![editor.view(), status_bar::view(editor.editor(), status, buffer, Layout::Run)].into()
}

/// The editor with plugins' panels around it: bottom panels under it, then
/// left and right panels beside that. Each panel takes the share of the
/// window its spec asks for (as a portion, so too many panels shrink rather
/// than push the editor out).
///
/// Clicking a panel gives it the keys; clicking the editor takes them back.
fn with_panels<'a>(
    editor: Element<'a, Layout>,
    panels: &'a Panels,
    buffer_text: impl Fn(BufferId) -> Option<&'a Rope>,
    typed: &'a Typed,
    areas: &'a Areas,
) -> Element<'a, Layout> {
    if panels.iter().next().is_none() {
        return editor;
    }
    let focused = panels.focused_id();
    let editor: Element<'a, Layout> = mouse_area(editor).on_press(Layout::Focus(None)).into();
    let draw = |p: &'a crate::plugins::Panel| -> Element<'a, Layout> {
        let buffer = p.buffer().and_then(&buffer_text);
        let drawn = panel::view(p, focused == Some(p.id), buffer, typed, areas).map(|message| match message {
            PanelMessage::Ui(event) => Layout::Ui(event),
            other => Layout::Area(other),
        });
        mouse_area(drawn).on_press(Layout::Focus(Some(p.id))).into()
    };
    let share = |p: &crate::plugins::Panel| u16::from(p.spec.size);
    let placed = |placement: Placement| panels.iter().filter(move |p| p.spec.placement == placement);
    // The editor keeps at least a tenth of each direction.
    let left_over = |total: u16| 100u16.saturating_sub(total).max(10);

    // Every area is clipped to its own bounds, so nothing one draws (a long
    // line in the editor, say) can land on another, and a divider runs
    // between each, so the file and plugins' UI read as separate places.
    let bottom_total: u16 = placed(Placement::Bottom).map(share).sum();
    let editor_area = container(editor).height(FillPortion(left_over(bottom_total))).clip(true);
    let mut middle = Column::new().push(editor_area);
    for p in placed(Placement::Bottom) {
        middle = middle
            .push(divider(rule::horizontal(1)))
            .push(container(draw(p)).height(FillPortion(share(p))).clip(true));
    }

    let side_total: u16 = placed(Placement::Left).chain(placed(Placement::Right)).map(share).sum();
    let side = |p| container(draw(p)).width(FillPortion(share(p))).height(Fill).clip(true);
    let mut across = Row::new();
    for p in placed(Placement::Left) {
        across = across.push(side(p)).push(divider(rule::vertical(1)));
    }
    across = across.push(container(middle).width(FillPortion(left_over(side_total))).height(Fill).clip(true));
    for p in placed(Placement::Right) {
        across = across.push(divider(rule::vertical(1))).push(side(p));
    }
    across.height(Fill).into()
}

/// A line between the editor and a panel.
fn divider<'a>(rule: rule::Rule<'a>) -> Element<'a, Layout> {
    rule.style(|_| rule::Style {
        color: crate::theme::palette().divider,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    })
    .into()
}

/// A message when `due` comes. A thread sleeps until then, so this needs no
/// timer from the async runtime.
fn wake_at(due: std::time::Instant) -> Task<Message> {
    Task::perform(
        async move {
            let (done, wait) = iced::futures::channel::oneshot::channel();
            std::thread::spawn(move || {
                std::thread::sleep(due.saturating_duration_since(std::time::Instant::now()));
                let _ = done.send(());
            });
            let _ = wait.await;
        },
        |()| Message::Tick,
    )
}

/// Scroll a panel, as its keys asked.
fn scroll_task(id: PanelId, scroll: Scroll) -> Task<Message> {
    /// Pixels in a line of panel text, near enough for scrolling by lines.
    const LINE: f32 = 20.0;
    let target = panel::scroll_id(id);
    match scroll {
        Scroll::Lines(lines) => operation::scroll_by(target, AbsoluteOffset { x: 0.0, y: lines * LINE }),
        Scroll::Top => operation::snap_to(target, RelativeOffset { x: 0.0, y: 0.0 }),
        Scroll::Bottom => operation::snap_to_end(target),
    }
}

/// Turn a newly started shell's events into messages, for as long as it runs.
fn stream(started: Started) -> Task<Message> {
    match started {
        Some((generation, events)) => {
            Task::run(events, move |event| Message::Terminal(generation, event))
        }
        None => Task::none(),
    }
}

fn key_message(event: keyboard::Event) -> Option<Message> {
    keys::from_event(event).map(Message::Key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::app;

    fn press(key: char) -> Message {
        let chord = keys::parse_keys(&key.to_string()).unwrap()[0];
        Message::Key(KeyPress {
            key: chord.key,
            alt: chord.alt,
            ctrl: chord.ctrl,
            shift: chord.shift,
        })
    }

    #[test]
    fn keys_pressed_while_the_session_is_busy_wait_their_turn() {
        let session = app("abc");
        let mut window = super::App {
            frame: Frame::of(&session),
            session: Some(Box::new(session)),
            inbox: VecDeque::new(),
            outputs: Vec::new(),
            typed: Typed::new(),
            areas: Areas::new(),
            terminal: Panel::new(TerminalConfig::default()),
            terminal_revision: 0,
            timer_wake: None,
        };
        // The first key sends the session off in a task; the view falls back to
        // the frame it left behind.
        let _ = window.update(press('i'));
        assert!(window.session.is_none());
        assert_eq!(window.frame.editor.editor().slice(0, 3), "abc");
        // Keys arriving meanwhile are kept, in order, for its return.
        let _ = window.update(press('x'));
        let _ = window.update(press('y'));
        assert_eq!(window.inbox.len(), 2);
    }

    #[test]
    fn panels_are_laid_out_and_typing_in_them_is_kept() {
        use crate::plugins::Content;
        use crate::plugins::ui_types::{InputSpec, PanelSpec, Widget, WidgetKind};

        let mut session = app("abc");
        let spec = |placement| PanelSpec {
            title: "test".into(),
            placement,
            size: 30,
            mode: None,
        };
        let input = Widget {
            id: "name".into(),
            parent: None,
            kind: WidgetKind::Input(InputSpec {
                placeholder: "name".into(),
                value: String::new(),
            }),
        };
        let panels = &mut session.core.panels;
        let widgets = panels
            .open(1, spec(Placement::Right), Content::Widgets(vec![input]))
            .unwrap();
        let goals = session.core.create_buffer("*goals*", "1 goal\n");
        let panels = &mut session.core.panels;
        panels.open(1, spec(Placement::Bottom), Content::Buffer(goals)).unwrap();
        panels.open(1, spec(Placement::Left), Content::Buffer(999)).unwrap();

        let mut window = super::App {
            frame: Frame::of(&session),
            session: Some(Box::new(session)),
            inbox: VecDeque::new(),
            outputs: Vec::new(),
            typed: Typed::new(),
            areas: Areas::new(),
            terminal: Panel::new(TerminalConfig::default()),
            terminal_revision: 0,
            timer_wake: None,
        };
        // Drawn from the session, and from the frame while it's away.
        let _ = window.view();
        let session = window.session.take();
        let _ = window.view();
        window.session = session;

        let typed = UiEvent {
            panel: widgets,
            widget: "name".into(),
            action: UiAction::InputChanged("Ada".into()),
        };
        window.session.take(); // busy, so the event waits
        let _ = window.update(Message::Ui(typed));
        assert_eq!(window.typed[&(widgets, "name".to_string())].1, "Ada");
        assert_eq!(window.outputs.len(), 1, "and the plugin will hear of it");
    }

    #[test]
    fn text_areas_keep_typing_until_sent() {
        use crate::plugins::Content;
        use crate::plugins::ui_types::{PanelSpec, TextAreaSpec, Widget, WidgetKind};
        use iced::widget::text_editor::{Action, Edit};

        let mut session = app("abc");
        let area = |value: &str| {
            vec![Widget {
                id: "prompt".into(),
                parent: None,
                kind: WidgetKind::TextArea(TextAreaSpec {
                    placeholder: "ask".into(),
                    value: value.into(),
                    rows: 3,
                }),
            }]
        };
        let spec = PanelSpec {
            title: "chat".into(),
            placement: Placement::Right,
            size: 30,
            mode: None,
        };
        let id = session.core.panels.open(1, spec, Content::Widgets(area(""))).unwrap();
        // A plugin can put the cursor in it.
        assert!(session.core.panels.focus_input(1, id, "prompt".into()));
        assert!(!session.core.panels.focus_input(2, id, "prompt".into()), "only its owner");
        assert_eq!(session.core.panels.take_input_focus(), [(id, "prompt".to_string())]);

        let mut window = super::App {
            frame: Frame::of(&session),
            session: Some(Box::new(session)),
            inbox: VecDeque::new(),
            outputs: Vec::new(),
            typed: Typed::new(),
            areas: Areas::new(),
            terminal: Panel::new(TerminalConfig::default()),
            terminal_revision: 0,
            timer_wake: None,
        };
        let key = (id, "prompt".to_string());
        let sync = |window: &mut super::App| {
            let panels = &window.session.as_ref().unwrap().core.panels;
            panel::sync_areas(&mut window.areas, panels);
        };
        sync(&mut window);
        let _ = window.view();

        // Typing, over two lines.
        for c in "hi\nthere".chars() {
            let edit = if c == '\n' { Edit::Enter } else { Edit::Insert(c) };
            let _ = window.update(Message::Area(PanelMessage::Edit(id, "prompt".into(), Action::Edit(edit))));
        }
        assert_eq!(window.areas[&key].content.text(), "hi\nthere");
        // The plugin redrawing its panel with the same value keeps it.
        sync(&mut window);
        assert_eq!(window.areas[&key].content.text(), "hi\nthere");

        // Sending hands the plugin the text, and empties the box.
        window.session.take(); // busy, so the event waits
        let _ = window.update(Message::Area(PanelMessage::Submit(id, "prompt".into())));
        assert_eq!(window.areas[&key].content.text(), "");
        match &window.outputs[..] {
            [External::Ui(UiEvent { action: UiAction::Submitted(text), .. })] => assert_eq!(text, "hi\nthere"),
            other => panic!("expected the text to be sent: {other:?}"),
        }
    }

    #[test]
    fn the_key_hint_box_is_drawn_over_the_editor() {
        let mut session = app("abc");
        let space = keys::parse_keys("<space>").unwrap();
        let mut hint = session.core.registry.prefix_options("normal", &space, |_| None);
        // Enough entries for two columns, so both layouts are drawn.
        let entry = hint.entries[0].clone();
        while hint.entries.len() <= 12 {
            hint.entries.push(entry.clone());
        }
        session.core.key_hint = Some(hint);
        let mut window = super::App {
            frame: Frame::of(&session),
            session: Some(Box::new(session)),
            inbox: VecDeque::new(),
            outputs: Vec::new(),
            typed: Typed::new(),
            areas: Areas::new(),
            terminal: Panel::new(TerminalConfig::default()),
            terminal_revision: 0,
            timer_wake: None,
        };
        // From the session, and from the frame while it's away.
        let _ = window.view();
        assert!(window.frame.key_hint.is_some());
        window.session = None;
        let _ = window.view();
    }
}
