//! Arrow's core plugin: Kakoune-style modes, editing commands and key bindings.
//!
//! Editing works through dots: cursors that are also selections. Most commands run
//! once at every dot. `.` spawns a new dot on the line below the newest one and
//! `,` removes the oldest.
//!
//! The keys are split by hand (see [`NORMAL_BINDINGS`]): selecting on the
//! right, changing mode on the left.
//!
//! The editor only stores text and dots, so all behaviour lives here: moving and
//! resizing dots, shifting every dot when the text changes ([`edit`]), merging
//! dots that overlap, keeping a final newline, and undo history (one per buffer;
//! the yank register is shared, so text can be copied between buffers). It uses the same
//! `editor` and `registry` interfaces (`wit/editor.wit`, `wit/registry.wit`) any other plugin uses, so a
//! plugin loaded later can replace any of these commands or bindings.
//!
//! How it stays fast on big buffers and with many dots:
//!
//! - **Undo keeps snapshots in the host** (`take-snapshot`). They share the text
//!   with the buffer, so taking one is O(1), and `changed-since` usually
//!   answers from a revision counter. Nothing copies the buffer into the plugin.
//! - **Edits shift the dots in the host** (`edit`), in one call per edit
//!   rather than fetching every dot and sending it back.
//! - **Line boundaries come from the host's line index** (`line-start`,
//!   `line-end`, `line-index`), not from scanning a character at a time.
//! - **Other character-by-character scans read a local copy** of the text
//!   around them ([`char_at`]'s window), refreshed only when the text changes.
//! - **Merging dots sorts them once** (O(n log n)) instead of comparing each
//!   with every other.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

wit_bindgen::generate!({
    world: "plugin",
    path: "../../wit",
    additional_derives: [PartialEq, Eq],
});

use arrow::plugin::editor as ed;
use arrow::plugin::registry as reg;
use arrow::plugin::syntax;
use arrow::plugin::types::{Menu, MenuItem, Selection};
use arrow::plugin::ui;

struct Core;

impl Guest for Core {
    fn init() {
        keep_final_newline();
        // Start tracking from here, so edits other plugins make before our first
        // command (like loading a file) can be undone.
        remember_state();
        reg::define_mode("normal", None);
        reg::define_mode("insert", Some("insert-char"));
        // Selecting syntax tree nodes happens here, and only here.
        reg::define_mode("ast", None);

        for command in COMMANDS {
            reg::register_command(command.name, command.description, command.takes_char);
        }
        for (mode, bindings) in [("normal", NORMAL_BINDINGS), ("insert", INSERT_BINDINGS), ("ast", AST_BINDINGS)] {
            for (keys, command) in bindings {
                if let Err(error) = reg::bind_key(mode, keys, command) {
                    ed::message(&format!("core: {error}"));
                }
            }
        }
        let _ = reg::name_prefix("normal", "m", "goto");
        let _ = reg::name_prefix("normal", "M", "extend to");
        let _ = reg::name_prefix("ast", "m", "go to node");
    }

    fn run_command(name: String, arg: Option<String>) {
        follow_buffer();
        // Other plugins may have edited the text since our last command.
        forget_window();
        let arg = arg.as_deref();
        let Some(command) = COMMANDS.iter().find(|c| c.name == name) else {
            ed::message(&format!("core has no command `{name}`"));
            return;
        };
        let history = !matches!(command.name, "undo" | "redo");
        if history {
            begin_undo_group();
        }
        if command.yanks {
            yank_all();
        }
        match command.scope {
            Scope::Once => (command.run)(arg),
            Scope::EachDot => {
                // `edit` shifts every dot after each change, so indices stay valid.
                for index in 0..dot_count() {
                    DOT.set(index);
                    (command.run)(arg);
                }
            }
        }
        merge_dots();
        if history {
            end_undo_group();
        }
        remember_state();
    }

    fn on_event(_event: Event) {}
}

export!(Core);

// ----- Plugin state (lives as long as the plugin instance) -----

/// The editor's text and dots at one moment, for undo, kept by the host.
///
/// Holding one costs almost nothing: the host shares the text with the buffer
/// (a rope clone) and gives us an id. Dropping the value tells the host to
/// forget the snapshot, so steps are freed as they leave the undo and redo
/// stacks (when a new edit clears the redo stack, say).
struct Snapshot(u32);

impl Snapshot {
    fn take() -> Self {
        Self(ed::take_snapshot())
    }

    /// Whether the buffer's text differs from this snapshot's. The host answers
    /// from a revision counter unless the text was edited since.
    fn changed(&self) -> bool {
        ed::changed_since(self.0)
    }

    /// Put the buffer back as it was. O(1): the host swaps the rope back in.
    fn restore(&self) {
        ed::restore_snapshot(self.0);
        forget_window();
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        ed::drop_snapshot(self.0);
    }
}

#[derive(Default)]
struct State {
    /// The yank register: one entry per dot that was yanked.
    register: Vec<String>,
    /// Commands run from the command menu, most recent first.
    recent_commands: Vec<String>,
    /// The buffer `history` belongs to.
    buffer: u32,
    history: History,
    /// The other buffers' histories, kept while they aren't current.
    parked: HashMap<u32, History>,
}

/// What belongs to one buffer: its undo history, and where its dots aim.
#[derive(Default)]
struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// State at the start of the current undo group, if one is open. A group
    /// stays open for a whole insert session.
    group: Option<Snapshot>,
    /// State after our last command, to notice edits other plugins made since.
    known: Option<Snapshot>,
    /// Per dot: the column to aim for in vertical motion, and where the cursor was
    /// left. If the cursor has moved since, the goal no longer applies.
    goals: Vec<Option<(u32, u32)>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    /// The dot the current per-dot command is working on.
    static DOT: Cell<u32> = const { Cell::new(0) };
    /// Text copied from the buffer for [`char_at`].
    static WINDOW: RefCell<Window> = const { RefCell::new(Window { start: 0, chars: Vec::new() }) };
}

/// Characters `start..start + chars.len()` of the buffer, as copied for
/// [`char_at`]. Empty when forgotten.
struct Window {
    start: u32,
    chars: Vec<char>,
}

/// How many characters [`char_at`] copies at a time.
const WINDOW_SIZE: u32 = 4096;

/// Use the current buffer's history. If another buffer became current since our
/// last command, park the old buffer's history and pick up the new one's (a
/// buffer we haven't seen starts with none).
fn follow_buffer() {
    let current = ed::get_buffer_id();
    STATE.with(|s| {
        let state = &mut *s.borrow_mut();
        if state.buffer != current {
            let previous = std::mem::take(&mut state.history);
            state.parked.insert(state.buffer, previous);
            state.history = state.parked.remove(&current).unwrap_or_default();
            state.buffer = current;
        }
    });
}

/// Copy every dot's text into the register.
fn yank_all() {
    let texts: Vec<String> = ed::get_dots()
        .iter()
        .map(|dot| ed::slice(dot.anchor.min(dot.cursor), dot.anchor.max(dot.cursor) + 1))
        .collect();
    STATE.with(|s| s.borrow_mut().register = texts);
}

/// What to paste at the current dot: its own yanked text if there is one, or the
/// last yanked text (so one yank can be pasted at every dot).
fn register_for_dot() -> Option<String> {
    STATE.with(|s| {
        let register = &s.borrow().register;
        register
            .get(DOT.get() as usize)
            .or(register.last())
            .cloned()
    })
}

// ----- Commands -----

/// A command's implementation. The argument is the typed character for
/// `takes_char` commands, or the chosen value when a menu runs the command.
type Run = fn(Option<&str>);

/// The first character of an argument, for `takes_char` commands.
fn first_char(arg: Option<&str>) -> Option<char> {
    arg.and_then(|text| text.chars().next())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Run once at each dot (with `DOT` set to it).
    EachDot,
    /// Run once for the whole editor.
    Once,
}

struct Command {
    name: &'static str,
    description: &'static str,
    takes_char: bool,
    scope: Scope,
    /// Copy every dot's text into the register before running.
    yanks: bool,
    run: Run,
}

impl Command {
    const fn each(name: &'static str, description: &'static str, run: Run) -> Self {
        Self {
            name,
            description,
            takes_char: false,
            scope: Scope::EachDot,
            yanks: false,
            run,
        }
    }

    const fn once(name: &'static str, description: &'static str, run: Run) -> Self {
        Self {
            scope: Scope::Once,
            ..Self::each(name, description, run)
        }
    }

    const fn takes_char(mut self) -> Self {
        self.takes_char = true;
        self
    }

    const fn yanks(mut self) -> Self {
        self.yanks = true;
        self
    }
}

const COMMANDS: &[Command] = &[
    // The command menu, built on the host's generic menu
    Command::once("command-menu", "Pick a command to run", |_| open_command_menu()),
    Command::once("execute-command", "Run the command named by the argument", |arg| {
        if let Some(name) = arg {
            execute_command(name);
        }
    }),
    Command::once("describe-bindings", "List every key binding and what it does", |_| {
        open_bindings_menu()
    }),
    Command::once("show-message", "Show the argument in the status bar", |arg| {
        if let Some(text) = arg {
            ed::message(text);
        }
    }),
    // Movement
    Command::each("move-left", "Move each dot left", |_| move_horizontal(false, false)),
    Command::each("move-right", "Move each dot right", |_| move_horizontal(true, false)),
    Command::each("move-up", "Move each dot up", |_| move_vertical(false, false)),
    Command::each("move-down", "Move each dot down", |_| move_vertical(true, false)),
    Command::each("extend-left", "Extend each dot left", |_| move_horizontal(false, true)),
    Command::each("extend-right", "Extend each dot right", |_| move_horizontal(true, true)),
    Command::each("extend-up", "Extend each dot up", |_| move_vertical(false, true)),
    Command::each("extend-down", "Extend each dot down", |_| move_vertical(true, true)),
    // Goto
    Command::each("goto-line-start", "Go to the start of the line", |_| move_to(line_start(cursor()), false)),
    Command::each("goto-line-end", "Go to the last character of the line", |_| move_to(line_last_char(cursor()), false)),
    Command::each("goto-line-newline", "Go past the last character of the line", |_| move_to(line_end(cursor()), false)),
    Command::each("goto-first-non-blank", "Go to the first non-blank character", |_| move_to(first_non_blank(cursor()), false)),
    Command::each("goto-buffer-start", "Go to the start of the buffer", |_| move_to(0, false)),
    Command::each("goto-last-line", "Go to the start of the last line", |_| move_to(line_start(last()), false)),
    Command::each("goto-buffer-end", "Go to the end of the buffer", |_| move_to(last(), false)),
    Command::each("extend-to-line-start", "Extend to the start of the line", |_| move_to(line_start(cursor()), true)),
    Command::each("extend-to-line-end", "Extend to the last character of the line", |_| move_to(line_last_char(cursor()), true)),
    Command::each("extend-to-first-non-blank", "Extend to the first non-blank character", |_| move_to(first_non_blank(cursor()), true)),
    Command::each("extend-to-buffer-start", "Extend to the start of the buffer", |_| move_to(0, true)),
    Command::each("extend-to-last-line", "Extend to the start of the last line", |_| move_to(line_start(last()), true)),
    Command::each("extend-to-buffer-end", "Extend to the end of the buffer", |_| move_to(last(), true)),
    // Words
    Command::each("select-next-word", "Select the next word and trailing space", |_| select_word(Motion::Next, false, false)),
    Command::each("select-word-end", "Select to the end of the word", |_| select_word(Motion::End, false, false)),
    Command::each("select-previous-word", "Select back to the start of the word", |_| select_word(Motion::Previous, false, false)),
    Command::each("extend-next-word", "Extend to the next word", |_| select_word(Motion::Next, false, true)),
    Command::each("extend-word-end", "Extend to the end of the word", |_| select_word(Motion::End, false, true)),
    Command::each("extend-previous-word", "Extend back to the start of the word", |_| select_word(Motion::Previous, false, true)),
    Command::each("select-next-big-word", "Select the next WORD (whitespace separated)", |_| select_word(Motion::Next, true, false)),
    Command::each("select-big-word-end", "Select to the end of the WORD", |_| select_word(Motion::End, true, false)),
    Command::each("select-previous-big-word", "Select back to the start of the WORD", |_| select_word(Motion::Previous, true, false)),
    Command::each("extend-next-big-word", "Extend to the next WORD", |_| select_word(Motion::Next, true, true)),
    Command::each("extend-big-word-end", "Extend to the end of the WORD", |_| select_word(Motion::End, true, true)),
    Command::each("extend-previous-big-word", "Extend back to the start of the WORD", |_| select_word(Motion::Previous, true, true)),
    // Selections
    Command::each("select-line", "Select the whole line, or extend to the next line", |_| select_line()),
    Command::once("select-all", "Replace all dots with one covering the buffer", |_| {
        ed::set_dots(&[Selection {
            anchor: 0,
            cursor: last(),
        }]);
    }),
    Command::each("collapse-selection", "Shrink each dot to its cursor", |_| {
        let c = cursor();
        set_dot(c, c);
    }),
    Command::each("flip-selection", "Swap each dot's cursor and anchor", |_| {
        let dot = dot();
        set_dot(dot.cursor, dot.anchor);
    }),
    // Dots
    Command::once("spawn-dot", "Add a dot on the line below the newest one", |_| spawn_dot()),
    Command::once("remove-oldest-dot", "Remove the oldest dot", |_| {
        let dots = ed::get_dots();
        if dots.len() > 1 {
            ed::set_dots(&dots[1..]);
        } else {
            ed::message("only one dot");
        }
    }),
    // Insert mode
    Command::each("insert-before", "Insert before each dot", |_| start_insert(dot_start())),
    Command::each("insert-after", "Insert after each dot", |_| start_insert((dot_end() + 1).min(last()))),
    Command::each("insert-at-line-start", "Insert at the first non-blank of the line", |_| start_insert(first_non_blank(dot_start()))),
    Command::each("insert-at-line-end", "Insert at the end of the line", |_| start_insert(line_end(dot_end()))),
    Command::each("open-line-below", "Open a new line below and insert", |_| open_line(true)),
    Command::each("open-line-above", "Open a new line above and insert", |_| open_line(false)),
    Command::each("change-selection", "Delete each dot's text and insert", |_| {
        let start = delete_dot_text();
        start_insert(start);
    })
    .yanks(),
    Command::each("normal-mode", "Return to normal mode", |_| {
        let _ = ed::set_mode("normal");
        let c = cursor().min(last());
        set_dot(c, c);
    }),
    Command::each("insert-char", "Insert the typed character", |arg| {
        if let Some(c) = first_char(arg) {
            insert_at_cursor(&c.to_string());
        }
    })
    .takes_char(),
    Command::each("insert-newline", "Insert a newline, keeping indentation", |_| {
        let indent = leading_blanks(cursor());
        insert_at_cursor(&format!("\n{indent}"));
    }),
    Command::each("insert-tab", "Insert indentation", |_| insert_at_cursor(INDENT)),
    Command::each("delete-char-before", "Delete the character before each dot", |_| {
        let c = cursor();
        if c > 0 {
            edit(c - 1, c, "");
            set_dot(c - 1, c - 1);
        }
    }),
    Command::each("delete-char-after", "Delete the character after each dot", |_| {
        let c = cursor();
        if c < last() {
            edit(c, c + 1, "");
        }
    }),
    // Editing
    Command::each("delete-selection", "Yank and delete each dot's text", |_| {
        delete_dot_text();
    })
    .yanks(),
    Command::each("delete-selection-no-yank", "Delete each dot's text without yanking", |_| {
        delete_dot_text();
    }),
    Command::once("yank", "Copy each dot's text", |_| {
        let count: usize = STATE.with(|s| s.borrow().register.len());
        let chars: usize = STATE.with(|s| s.borrow().register.iter().map(|t| t.chars().count()).sum());
        ed::message(&if count == 1 {
            format!("yanked {chars} chars")
        } else {
            format!("yanked {count} selections ({chars} chars)")
        });
    })
    .yanks(),
    Command::each("paste-after", "Paste after each dot", |_| paste(true)),
    Command::each("paste-before", "Paste before each dot", |_| paste(false)),
    Command::each("replace-with-yank", "Replace each dot's text with the yanked text", |_| {
        let Some(text) = register_for_dot() else {
            ed::message("register is empty");
            return;
        };
        let start = dot_start();
        edit(start, dot_end() + 1, &text);
        set_dot(start, start + char_count(&text).max(1) - 1);
    }),
    Command::each("replace-chars", "Replace each selected character", |arg| {
        if let Some(c) = first_char(arg) {
            map_dot_text(|x| if x == '\n' { x } else { c });
        }
    })
    .takes_char(),
    Command::each("uppercase", "Uppercase each dot's text", |_| map_dot_text(upper)),
    Command::each("lowercase", "Lowercase each dot's text", |_| map_dot_text(lower)),
    Command::each("swap-case", "Swap the case of each dot's text", |_| {
        map_dot_text(|c| if c.is_uppercase() { lower(c) } else { upper(c) })
    }),
    Command::each("indent", "Indent the lines under each dot", |_| indent(true)),
    Command::each("dedent", "Dedent the lines under each dot", |_| indent(false)),
    // Syntax tree nodes, in ast mode
    Command::once("ast-mode", "Select syntax tree nodes: h j k l move between them, Esc keeps the selection", |_| {
        enter_ast_mode()
    }),
    Command::once("ast-done", "Leave ast mode, keeping the selected nodes", |_| {
        let _ = ed::set_mode("normal");
    }),
    Command::each("ast-parent", "Grow each dot to the syntax node around it", |_| ast_step(AstStep::Parent)),
    Command::each("ast-child", "Shrink each dot to the first syntax node inside it", |_| ast_step(AstStep::Child)),
    Command::each("ast-next", "Move each dot to the next syntax node beside it", |_| ast_step(AstStep::Next)),
    Command::each("ast-previous", "Move each dot to the syntax node before it", |_| ast_step(AstStep::Previous)),
    Command::each("ast-extend-next", "Grow each dot over the next syntax node beside it", |_| ast_extend(true)),
    Command::each("ast-extend-previous", "Grow each dot over the syntax node before it", |_| ast_extend(false)),
    Command::each("ast-first-sibling", "Move each dot to the first syntax node beside it", |_| {
        ast_step(AstStep::FirstSibling)
    }),
    Command::each("ast-last-sibling", "Move each dot to the last syntax node beside it", |_| {
        ast_step(AstStep::LastSibling)
    }),
    Command::each("ast-top-level", "Grow each dot to the top-level item it's in", |_| ast_step(AstStep::TopLevel)),
    Command::once("ast-select-children", "A dot on each syntax node inside each dot's node", |_| {
        ast_spread(AstSpread::Children)
    }),
    Command::once("ast-select-siblings", "A dot on each syntax node beside each dot's node", |_| {
        ast_spread(AstSpread::Siblings)
    }),
    Command::each("ast-inside", "Select inside a text object: f function, t type, a argument, c comment, T test", |arg| {
        select_object(arg, ObjectPart::Inside)
    })
    .takes_char(),
    Command::each("ast-around", "Select a whole text object: f function, t type, a argument, c comment, T test", |arg| {
        select_object(arg, ObjectPart::Around)
    })
    .takes_char(),
    Command::each("ast-next-object", "Go to the next text object: f function, t type, a argument, c comment, T test", |arg| {
        select_object(arg, ObjectPart::Next)
    })
    .takes_char(),
    Command::each(
        "ast-previous-object",
        "Go to the previous text object: f function, t type, a argument, c comment, T test",
        |arg| select_object(arg, ObjectPart::Previous),
    )
    .takes_char(),
    Command::once("undo", "Undo the last change", |_| {
        if !step_history(true) {
            ed::message("nothing left to undo");
        }
    }),
    Command::once("redo", "Redo the last undone change", |_| {
        if !step_history(false) {
            ed::message("nothing left to redo");
        }
    }),
];

/// Normal mode's keys. The keyboard is split by job (QWERTY, down the
/// middle): everything that selects is on the right hand (h j k l, the
/// arrows, u i o for words, ' " for lines and all, m for goto, ; , . for
/// dots), and everything that changes mode is on the left (f a e s for
/// insert, v for ast mode, Esc back). Editing keys sit where they fit.
const NORMAL_BINDINGS: &[(&str, &str)] = &[
    // The command menu is part of the app; the key that opens it is ours.
    (":", "command-menu"),
    ("<a-x>", "command-menu"),
    ("?", "describe-bindings"),
    // ----- Right hand: selection -----
    // Dots: . adds one, , removes the oldest.
    (".", "spawn-dot"),
    (",", "remove-oldest-dot"),
    // Movement
    ("h", "move-left"),
    ("j", "move-down"),
    ("k", "move-up"),
    ("l", "move-right"),
    ("H", "extend-left"),
    ("J", "extend-down"),
    ("K", "extend-up"),
    ("L", "extend-right"),
    ("<left>", "move-left"),
    ("<down>", "move-down"),
    ("<up>", "move-up"),
    ("<right>", "move-right"),
    ("<s-left>", "extend-left"),
    ("<s-down>", "extend-down"),
    ("<s-up>", "extend-up"),
    ("<s-right>", "extend-right"),
    ("<home>", "goto-line-start"),
    ("<end>", "goto-line-end"),
    ("<s-home>", "extend-to-line-start"),
    ("<s-end>", "extend-to-line-end"),
    // Words, left to right along the top row: back, to the end, forward.
    ("u", "select-previous-word"),
    ("i", "select-word-end"),
    ("o", "select-next-word"),
    ("U", "extend-previous-word"),
    ("I", "extend-word-end"),
    ("O", "extend-next-word"),
    ("<a-u>", "select-previous-big-word"),
    ("<a-i>", "select-big-word-end"),
    ("<a-o>", "select-next-big-word"),
    ("<a-U>", "extend-previous-big-word"),
    ("<a-I>", "extend-big-word-end"),
    ("<a-O>", "extend-next-big-word"),
    // Lines, and everything
    ("'", "select-line"),
    ("\"", "select-all"),
    (";", "collapse-selection"),
    ("<a-;>", "flip-selection"),
    // Goto (m, "move to"), and extend to (M)
    ("mh", "goto-line-start"),
    ("ml", "goto-line-end"),
    ("mi", "goto-first-non-blank"),
    ("mk", "goto-buffer-start"),
    ("mj", "goto-last-line"),
    ("mn", "goto-buffer-end"),
    ("Mh", "extend-to-line-start"),
    ("Ml", "extend-to-line-end"),
    ("Mi", "extend-to-first-non-blank"),
    ("Mk", "extend-to-buffer-start"),
    ("Mj", "extend-to-last-line"),
    ("Mn", "extend-to-buffer-end"),
    // ----- Left hand: changing mode -----
    // Insert: f before ("front"), a after; uppercase for the line's ends.
    ("f", "insert-before"),
    ("a", "insert-after"),
    ("F", "insert-at-line-start"),
    ("A", "insert-at-line-end"),
    // e "enters" a new line below, E above.
    ("e", "open-line-below"),
    ("E", "open-line-above"),
    ("s", "change-selection"),
    // Syntax tree nodes are selected in ast mode.
    ("v", "ast-mode"),
    // ----- Editing -----
    ("d", "delete-selection"),
    ("<a-d>", "delete-selection-no-yank"),
    ("y", "yank"),
    ("p", "paste-after"),
    ("P", "paste-before"),
    ("R", "replace-with-yank"),
    ("r", "replace-chars"),
    ("~", "uppercase"),
    ("`", "lowercase"),
    ("<a-`>", "swap-case"),
    (">", "indent"),
    ("<lt>", "dedent"),
    ("z", "undo"),
    ("Z", "redo"),
    // The host's own commands: plugins can bind them, but only the host writes
    // files or runs the terminal.
    ("<c-s>", "write"),
    ("<c-t>", "terminal"),
    ("<a-t>", "terminal-toggle"),
    ("<space>t", "terminal"),
    ("<c-w>", "panel-focus"),
];

/// Ast mode: the tree in place of lines and characters. As in normal mode,
/// selecting is on the right hand and leaving on the left. h j k l move as
/// the tree is drawn: k out to the parent, j in to the first child, h and l
/// to the siblings either side. The editing keys act on what's selected, as
/// in normal mode, without leaving.
const AST_BINDINGS: &[(&str, &str)] = &[
    // ----- Right hand: selection -----
    ("k", "ast-parent"),
    ("j", "ast-child"),
    ("h", "ast-previous"),
    ("l", "ast-next"),
    ("<up>", "ast-parent"),
    ("<down>", "ast-child"),
    ("<left>", "ast-previous"),
    ("<right>", "ast-next"),
    // Uppercase grows the selection, as in normal mode.
    ("H", "ast-extend-previous"),
    ("L", "ast-extend-next"),
    ("<s-left>", "ast-extend-previous"),
    ("<s-right>", "ast-extend-next"),
    // A dot per node: J every child (down), K every sibling (this level).
    ("J", "ast-select-children"),
    ("K", "ast-select-siblings"),
    ("mh", "ast-first-sibling"),
    ("ml", "ast-last-sibling"),
    ("mk", "ast-top-level"),
    // Text objects, from queries/<language>/textobjects.scm: then a letter.
    // i inside, o all of it ("outside").
    ("i", "ast-inside"),
    ("o", "ast-around"),
    ("]", "ast-next-object"),
    ("[", "ast-previous-object"),
    // ----- Left hand: changing mode -----
    ("<esc>", "ast-done"),
    ("v", "ast-done"),
    ("s", "change-selection"),
    // ----- Editing -----
    ("d", "delete-selection"),
    ("y", "yank"),
    ("p", "paste-after"),
    ("R", "replace-with-yank"),
    ("z", "undo"),
    ("Z", "redo"),
    (":", "command-menu"),
];

const INSERT_BINDINGS: &[(&str, &str)] = &[
    ("<esc>", "normal-mode"),
    ("<ret>", "insert-newline"),
    ("<tab>", "insert-tab"),
    ("<backspace>", "delete-char-before"),
    ("<del>", "delete-char-after"),
    ("<left>", "move-left"),
    ("<right>", "move-right"),
    ("<up>", "move-up"),
    ("<down>", "move-down"),
    ("<home>", "goto-line-start"),
    ("<end>", "goto-line-newline"),
    ("<c-s>", "write"),
    ("<c-t>", "terminal"),
    ("<a-t>", "terminal-toggle"),
    ("<c-w>", "panel-focus"),
];

const INDENT: &str = "    ";

// ----- The command menu -----

/// Open the host's generic menu listing every command: recently run ones first,
/// then shorter names, then alphabetically. Choosing one runs `execute-command`.
fn open_command_menu() {
    let recent = STATE.with(|s| s.borrow().recent_commands.clone());
    let mut commands: Vec<_> = reg::list_commands()
        .into_iter()
        .filter(|command| command.name != "execute-command")
        .collect();
    commands.sort_by_key(|command| {
        let rank = recent
            .iter()
            .position(|name| *name == command.name)
            .unwrap_or(usize::MAX);
        (rank, command.name.len(), command.name.clone())
    });
    let items = commands
        .into_iter()
        .map(|command| {
            // Name the plugin, except for this one, which provides the basics.
            let detail = if command.plugin == "core" {
                command.description
            } else {
                format!("{} ({})", command.description, command.plugin)
            };
            MenuItem {
                label: command.name.clone(),
                value: command.name,
                annotation: command.binding.unwrap_or_default(),
                detail,
            }
        })
        .collect();
    ui::open_menu(&Menu {
        prompt: "M-x".to_string(),
        input: String::new(),
        items,
        on_select: "execute-command".to_string(),
    });
}

/// Open the host's generic menu listing every key binding: normal mode first,
/// then other modes, each in the order the bindings were made. Rows read
/// "keys  command" so either can be searched; choosing one explains it.
fn open_bindings_menu() {
    let commands = reg::list_commands();
    let mut bindings = reg::list_bindings();
    // Stable sort: keeps the binding order within each mode.
    bindings.sort_by_key(|binding| binding.mode != "normal");
    let width = bindings
        .iter()
        .map(|binding| binding.keys.chars().count())
        .max()
        .unwrap_or(0);

    let items = bindings
        .into_iter()
        .map(|binding| {
            let command = commands.iter().find(|c| c.name == binding.command);
            let description = match command {
                Some(c) if c.plugin == "core" => c.description.clone(),
                Some(c) => format!("{} ({})", c.description, c.plugin),
                None => "unknown command".to_string(),
            };
            MenuItem {
                label: format!("{:<width$}  {}", binding.keys, binding.command),
                value: format!(
                    "{} in {} mode runs {}: {}",
                    binding.keys, binding.mode, binding.command, description
                ),
                annotation: binding.mode,
                detail: description,
            }
        })
        .collect();
    ui::open_menu(&Menu {
        prompt: "keys".to_string(),
        input: String::new(),
        items,
        on_select: "show-message".to_string(),
    });
}

/// Run the command chosen in the command menu, remembering it as recent.
fn execute_command(name: &str) {
    STATE.with(|s| {
        let recent = &mut s.borrow_mut().recent_commands;
        recent.retain(|entry| entry != name);
        recent.insert(0, name.to_string());
    });
    if !ed::run_command(name, None) {
        ed::message(&format!("no such command: {name}"));
    }
}

// ----- Editing, merging and undo: the behaviour the host leaves to us -----

/// Replace `start..end` (end exclusive) with `text`, and shift every dot so it
/// keeps pointing at the same text: dots after the change move by its size, and
/// dot ends inside the replaced range move to its start. Keeps the final newline.
///
/// The host's `edit` does the replacing and the shifting in one call. Doing the
/// shift here meant fetching every dot and sending them all back for each edit,
/// so a command at n dots copied n lists of n dots across the wasm boundary.
fn edit(start: u32, end: u32, text: &str) {
    let len = ed::len();
    let end = end.min(len);
    let start = start.min(end);
    // An edit that reaches the end of the text replaces the final newline. Put
    // it back in the same edit, so a dot left at the end of the text lands on
    // it (the host pulls dots back inside the text after each change).
    let removes_final_newline = end == len && !(start == end && text.is_empty());
    if removes_final_newline && !text.ends_with('\n') {
        ed::edit(start, end, &format!("{text}\n"));
    } else {
        ed::edit(start, end, text);
    }
    forget_window();
    keep_final_newline();
}

/// Like Kakoune, the buffer always ends with a newline.
fn keep_final_newline() {
    let len = ed::len();
    if len == 0 || ed::char_at(len - 1) != Some('\n') {
        ed::replace(len, len, "\n");
        forget_window();
    }
}

/// Merge dots that overlap (share a character) into the oldest of them, keeping
/// its direction. The merged dots stay in their original, oldest-first order.
///
/// How: sort the dots by where they start, so overlapping dots end up next to
/// each other, then make one pass that grows a group while the next dot starts
/// inside it. That is O(n log n); comparing each dot with every kept one, as
/// this used to, was O(n²) with many dots.
fn merge_dots() {
    let dots = ed::get_dots();
    if dots.len() < 2 {
        return;
    }
    let start = |dot: &Selection| dot.anchor.min(dot.cursor);
    let end = |dot: &Selection| dot.anchor.max(dot.cursor);

    // Dot indices by start (ties by age, so groups are deterministic).
    let mut by_start: Vec<usize> = (0..dots.len()).collect();
    by_start.sort_by_key(|&i| (start(&dots[i]), i));

    // Each group of overlapping dots as (oldest member, start, inclusive end).
    let mut groups: Vec<(usize, u32, u32)> = Vec::with_capacity(dots.len());
    for i in by_start {
        let (dot_start, dot_end) = (start(&dots[i]), end(&dots[i]));
        match groups.last_mut() {
            Some((oldest, _, group_end)) if dot_start <= *group_end => {
                *group_end = (*group_end).max(dot_end);
                *oldest = (*oldest).min(i);
            }
            _ => groups.push((i, dot_start, dot_end)),
        }
    }
    if groups.len() == dots.len() {
        return; // nothing overlapped
    }

    // Back into age order, each group taking its oldest member's direction.
    groups.sort_by_key(|&(oldest, _, _)| oldest);
    let merged: Vec<Selection> = groups
        .iter()
        .map(|&(oldest, start, end)| {
            let forward = dots[oldest].anchor <= dots[oldest].cursor;
            if forward {
                Selection { anchor: start, cursor: end }
            } else {
                Selection { anchor: end, cursor: start }
            }
        })
        .collect();
    ed::set_dots(&merged);
}

/// Open an undo group before a command, unless one is already open (as it is
/// throughout an insert session). Edits other plugins made since our last command
/// become their own undo step first.
///
/// Every command does this, motions included, so it must be cheap: taking a
/// snapshot is O(1), and `changed` compares revisions rather than text.
fn begin_undo_group() {
    STATE.with(|s| {
        let mut state = s.borrow_mut();
        if state.history.group.is_none() {
            if let Some(known) = state.history.known.take()
                && known.changed()
            {
                state.history.undo.push(known);
                state.history.redo.clear();
            }
            state.history.group = Some(Snapshot::take());
        }
    });
}

/// Close the group after a command, except in insert mode, so a whole insert
/// session undoes as one step.
fn end_undo_group() {
    if ed::get_mode() != "insert" {
        close_undo_group();
    }
}

/// Close the open group: it becomes an undo step if the text changed since it
/// opened. A group that changed nothing (a motion) is just dropped, which frees
/// its snapshot in the host.
fn close_undo_group() {
    STATE.with(|s| {
        let mut state = s.borrow_mut();
        if let Some(group) = state.history.group.take()
            && group.changed()
        {
            state.history.undo.push(group);
            state.history.redo.clear();
        }
    });
}

/// Remember the state after our command, to notice edits other plugins make
/// before the next one. Replacing the old `known` drops its snapshot.
fn remember_state() {
    let now = Snapshot::take();
    STATE.with(|s| s.borrow_mut().history.known = Some(now));
}

/// Undo (or redo) one step. Returns false if there is nothing to step to.
fn step_history(undo: bool) -> bool {
    // Count edits made by other plugins, and an open group, as steps first.
    begin_undo_group();
    close_undo_group();
    let current = Snapshot::take();
    let target = STATE.with(|s| {
        let state = &mut *s.borrow_mut();
        let (from, to) = if undo {
            (&mut state.history.undo, &mut state.history.redo)
        } else {
            (&mut state.history.redo, &mut state.history.undo)
        };
        let target = from.pop()?;
        to.push(current);
        Some(target)
    });
    match target {
        Some(target) => {
            target.restore();
            true
        }
        None => false,
    }
}

// ----- Dot and buffer helpers over the host API -----

fn dot_count() -> u32 {
    ed::get_dots().len() as u32
}

/// The dot the current command is working on.
fn dot() -> Selection {
    ed::get_dot(DOT.get()).unwrap_or_else(ed::get_selection)
}

fn set_dot(anchor: u32, cursor: u32) {
    ed::set_dot(DOT.get(), Selection { anchor, cursor });
}

fn cursor() -> u32 {
    dot().cursor
}

fn dot_start() -> u32 {
    let dot = dot();
    dot.anchor.min(dot.cursor)
}

/// Inclusive end of the dot.
fn dot_end() -> u32 {
    let dot = dot();
    dot.anchor.max(dot.cursor)
}

fn last() -> u32 {
    ed::len() - 1
}

/// The character at `index`, or a newline past the end of the text.
///
/// Word motions and similar scans call this once per character. Each call used
/// to be a host call; now it reads a window of the text copied into the plugin
/// (a few thousand characters around the position), fetching a new window only
/// when a scan leaves the current one. [`forget_window`] throws it away
/// whenever the text changes.
fn char_at(index: u32) -> char {
    WINDOW.with(|window| {
        let mut window = window.borrow_mut();
        let inside = index >= window.start && ((index - window.start) as usize) < window.chars.len();
        if !inside {
            // Most scans go forward, so start a little before `index`.
            let start = index.saturating_sub(WINDOW_SIZE / 4);
            window.start = start;
            window.chars = ed::slice(start, start.saturating_add(WINDOW_SIZE)).chars().collect();
        }
        window
            .chars
            .get(index.wrapping_sub(window.start) as usize)
            .copied()
            .unwrap_or('\n')
    })
}

/// Forget the copied window, because the text changed.
fn forget_window() {
    WINDOW.with(|window| window.borrow_mut().chars.clear());
}

fn char_count(text: &str) -> u32 {
    text.chars().count() as u32
}

/// Start of the line containing `index`, from the host's line index (O(log n),
/// where scanning back a character at a time was O(line length)).
fn line_start(index: u32) -> u32 {
    ed::line_start(index)
}

/// Index of the line's newline, also from the host's line index.
fn line_end(index: u32) -> u32 {
    ed::line_end(index)
}

/// Last character before the newline, or the newline on an empty line.
fn line_last_char(index: u32) -> u32 {
    let start = line_start(index);
    let end = line_end(index);
    if end > start { end - 1 } else { end }
}

/// Start of the line `lines` below the one containing `index`, if it exists.
fn line_below(index: u32, lines: u32) -> Option<u32> {
    let mut start = line_start(index);
    for _ in 0..lines {
        let end = line_end(start);
        if end + 1 >= ed::len() {
            return None;
        }
        start = end + 1;
    }
    Some(start)
}

/// Number of line breaks in `from..to`: the difference between their line
/// numbers, which the host knows without counting.
fn lines_between(from: u32, to: u32) -> u32 {
    ed::line_index(to).saturating_sub(ed::line_index(from))
}

fn first_non_blank(index: u32) -> u32 {
    let mut pos = line_start(index);
    loop {
        let c = char_at(pos);
        if c == '\n' || !c.is_whitespace() {
            return pos;
        }
        pos += 1;
    }
}

fn leading_blanks(index: u32) -> String {
    ed::slice(line_start(index), first_non_blank(index))
}

fn column(index: u32) -> u32 {
    index - line_start(index)
}

// ----- Dots -----

/// Copy the newest dot onto the lines just below it, keeping its columns (like
/// Kakoune's `C`). The new dot becomes the newest.
fn spawn_dot() {
    let newest = ed::get_selection();
    let (start, end) = (newest.anchor.min(newest.cursor), newest.anchor.max(newest.cursor));
    // Place the copy entirely below the original.
    let offset = lines_between(start, end) + 1;
    let place = |pos: u32| {
        line_below(pos, offset).map(|line| (line + column(pos)).min(line_end(line)))
    };
    match (place(newest.anchor), place(newest.cursor)) {
        (Some(anchor), Some(cursor)) => {
            let mut dots = ed::get_dots();
            dots.push(Selection { anchor, cursor });
            ed::set_dots(&dots);
        }
        _ => ed::message("no line below for a new dot"),
    }
}

// ----- Movement -----

fn move_to(pos: u32, extend: bool) {
    if extend {
        set_dot(dot().anchor, pos);
    } else {
        set_dot(pos, pos);
    }
}

fn move_horizontal(forward: bool, extend: bool) {
    let c = cursor();
    let pos = if forward {
        (c + 1).min(last())
    } else {
        c.saturating_sub(1)
    };
    move_to(pos, extend);
}

fn move_vertical(down: bool, extend: bool) {
    let index = DOT.get() as usize;
    let from = cursor();
    let goal = STATE.with(|s| s.borrow().history.goals.get(index).copied().flatten());
    let column = match goal {
        Some((column, at)) if at == from => column,
        _ => column(from),
    };
    let target_start = if down {
        line_below(from, 1)
    } else {
        let start = line_start(from);
        (start > 0).then(|| line_start(start - 1))
    };
    let pos = match target_start {
        Some(start) => (start + column).min(line_end(start)),
        None => from,
    };
    move_to(pos, extend);
    STATE.with(|s| {
        let goals = &mut s.borrow_mut().history.goals;
        if goals.len() <= index {
            goals.resize(index + 1, None);
        }
        goals[index] = Some((column, pos));
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Eol,
    Blank,
    Word,
    Punct,
}

#[derive(Clone, Copy)]
enum Motion {
    Next,
    End,
    Previous,
}

fn class(index: u32, big: bool) -> Class {
    let c = char_at(index);
    if c == '\n' {
        Class::Eol
    } else if c.is_whitespace() {
        Class::Blank
    } else if big || c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// Start point for a forward word motion: step over a class boundary and newlines.
fn forward_origin(big: bool) -> Option<u32> {
    let len = ed::len();
    let mut start = cursor();
    if start + 1 >= len {
        return None;
    }
    if class(start, big) != class(start + 1, big) {
        start += 1;
    }
    while start + 1 < len && char_at(start) == '\n' {
        start += 1;
    }
    Some(start)
}

fn select_word(motion: Motion, big: bool, extend: bool) {
    let len = ed::len();
    let found = match motion {
        // The word and the whitespace after it.
        Motion::Next => forward_origin(big).map(|start| {
            let mut end = start;
            let c = class(start, big);
            if c != Class::Blank && c != Class::Eol {
                while end + 1 < len && class(end + 1, big) == c {
                    end += 1;
                }
            }
            while end + 1 < len && class(end + 1, big) == Class::Blank {
                end += 1;
            }
            (start, end)
        }),
        // Leading whitespace and the word up to its end.
        Motion::End => forward_origin(big).map(|start| {
            let mut end = start;
            while end + 1 < len && class(end, big) == Class::Blank {
                end += 1;
            }
            let c = class(end, big);
            if c != Class::Eol {
                while end + 1 < len && class(end + 1, big) == c {
                    end += 1;
                }
            }
            (start, end)
        }),
        // Backwards to the start of the previous word.
        Motion::Previous => {
            let mut start = cursor();
            (start > 0).then(|| {
                if class(start, big) != class(start - 1, big) {
                    start -= 1;
                }
                while start > 0 && char_at(start) == '\n' {
                    start -= 1;
                }
                let mut end = start;
                while end > 0 && class(end, big) == Class::Blank {
                    end -= 1;
                }
                let c = class(end, big);
                if c != Class::Eol {
                    while end > 0 && class(end - 1, big) == c {
                        end -= 1;
                    }
                }
                (start, end)
            })
        }
    };
    if let Some((anchor, cursor)) = found {
        if extend {
            move_to(cursor, true);
        } else {
            set_dot(anchor, cursor);
        }
    }
}

// ----- Ast mode: selecting syntax tree nodes -----

/// Where an ast mode key moves a dot.
#[derive(Clone, Copy)]
enum AstStep {
    /// The node the dot is in (entering ast mode).
    Here,
    Parent,
    Child,
    Next,
    Previous,
    FirstSibling,
    LastSibling,
    /// The outermost node but the whole file: the item it's in.
    TopLevel,
}

/// Enter ast mode, selecting the node under each dot. A buffer without a
/// syntax tree (no grammar for its language) stays in normal mode.
fn enter_ast_mode() {
    if syntax::language().is_none() {
        ed::message("ast mode needs a syntax tree, and this buffer has no grammar");
        return;
    }
    let _ = ed::set_mode("ast");
    for index in 0..dot_count() {
        DOT.set(index);
        ast_step(AstStep::Here);
    }
}

/// Move the current dot to a node, as `step` says. Where there's nowhere to
/// go (the root's parent, a leaf's child, the last sibling's next), the dot
/// stays as it is.
fn ast_step(step: AstStep) {
    // Dots are inclusive; the host's ranges aren't.
    let (start, end) = (dot_start(), dot_end() + 1);
    let node = match step {
        AstStep::Here => syntax::node_covering(start, end, false),
        AstStep::Parent => syntax::node_covering(start, end, true),
        AstStep::Child => syntax::node_children(start, end).map(|children| children.into_iter().next()),
        AstStep::Next => siblings(start, end).map(|nodes| nodes.into_iter().find(|n| n.start >= end)),
        AstStep::Previous => siblings(start, end).map(|nodes| nodes.into_iter().rev().find(|n| n.end <= start)),
        AstStep::FirstSibling => siblings(start, end).map(|nodes| nodes.into_iter().next()),
        AstStep::LastSibling => siblings(start, end).map(|nodes| nodes.into_iter().last()),
        AstStep::TopLevel => top_level(start, end),
    };
    match node {
        Ok(Some(node)) => select_node(&node),
        Ok(None) => {}
        Err(error) => ed::message(&format!("ast mode: {error}")),
    }
}

/// Select a node with the current dot, if it has any text.
fn select_node(node: &syntax::Node) {
    if node.end > node.start {
        set_dot(node.start, node.end - 1);
    }
}

/// Grow the current dot over the next node beside it (or, with `next`
/// false, the one before it), keeping its other end where it is.
fn ast_extend(next: bool) {
    let (start, end) = (dot_start(), dot_end() + 1);
    match siblings(start, end) {
        Ok(nodes) if next => {
            if let Some(node) = nodes.into_iter().find(|n| n.start >= end && n.end > n.start) {
                set_dot(start, node.end - 1);
            }
        }
        Ok(nodes) => {
            if let Some(node) = nodes.into_iter().rev().find(|n| n.end <= start && n.end > n.start) {
                set_dot(end - 1, node.start);
            }
        }
        Err(error) => ed::message(&format!("ast mode: {error}")),
    }
}

/// The nodes at the same level as what `start..end` selects, itself
/// included, in order. That's the parent's children for a selected node,
/// and for a selection grown over several (`L`), the children of the node
/// they're all in.
fn siblings(start: u32, end: u32) -> Result<Vec<syntax::Node>, String> {
    let Some(covering) = syntax::node_covering(start, end, false)? else {
        return Ok(Vec::new());
    };
    let exactly_one = covering.start == start && covering.end == end;
    let parent = if exactly_one { syntax::node_covering(start, end, true)? } else { Some(covering) };
    match parent {
        Some(parent) => syntax::node_children(parent.start, parent.end),
        None => Ok(Vec::new()),
    }
}

/// The node `start..end` is in whose parent is the whole file: the
/// function or type around the cursor, say.
fn top_level(start: u32, end: u32) -> Result<Option<syntax::Node>, String> {
    let Some(mut node) = syntax::node_covering(start, end, false)? else {
        return Ok(None);
    };
    // A tree is rarely deeper than this; the cap only guards the loop.
    for _ in 0..1000 {
        match syntax::node_covering(node.start, node.end, true)? {
            Some(parent) if syntax::node_covering(parent.start, parent.end, true)?.is_some() => node = parent,
            _ => break,
        }
    }
    Ok(Some(node))
}

/// What `J` and `S` put a dot on.
#[derive(Clone, Copy)]
enum AstSpread {
    Children,
    Siblings,
}

/// Replace every dot with one dot per child (or sibling) of its node. A dot
/// with none is left as it is.
fn ast_spread(spread: AstSpread) {
    let mut dots = Vec::new();
    for dot in ed::get_dots() {
        let (start, end) = (dot.anchor.min(dot.cursor), dot.anchor.max(dot.cursor) + 1);
        let nodes = match spread {
            AstSpread::Children => syntax::node_children(start, end),
            AstSpread::Siblings => siblings(start, end),
        };
        match nodes {
            Ok(nodes) if nodes.iter().any(|n| n.end > n.start) => dots.extend(
                nodes
                    .iter()
                    .filter(|n| n.end > n.start)
                    .map(|n| Selection { anchor: n.start, cursor: n.end - 1 }),
            ),
            Ok(_) => dots.push(dot),
            Err(error) => {
                ed::message(&format!("ast mode: {error}"));
                return;
            }
        }
    }
    ed::set_dots(&dots);
}

// ----- Text objects, from queries/<language>/textobjects.scm -----

/// The query file text objects come from, with captures named as in
/// nvim-treesitter and Helix: `@function.inside`, `@class.around`…
const TEXT_OBJECTS: &str = "textobjects";

/// Which part of a text object a key selects.
#[derive(Clone, Copy)]
enum ObjectPart {
    Inside,
    Around,
    /// The next whole one after the dot.
    Next,
    /// The last whole one before the dot.
    Previous,
}

/// The text object a typed letter names, as its capture's first part.
fn text_object(key: Option<&str>) -> Option<&'static str> {
    Some(match first_char(key)? {
        'f' => "function",
        't' => "class",
        'a' => "parameter",
        'c' => "comment",
        'T' => "test",
        _ => return None,
    })
}

/// Select a text object with the current dot: the smallest one around it
/// (inside or whole), or the next or previous whole one.
fn select_object(key: Option<&str>, part: ObjectPart) {
    let Some(object) = text_object(key) else {
        ed::message("text objects: f function, t type, a argument, c comment, T test");
        return;
    };
    let (start, end) = (dot_start(), dot_end() + 1);
    let (name, range) = match part {
        ObjectPart::Inside => (format!("{object}.inside"), start..end),
        ObjectPart::Around => (format!("{object}.around"), start..end),
        ObjectPart::Next => (format!("{object}.around"), start..ed::len()),
        ObjectPart::Previous => (format!("{object}.around"), 0..end),
    };
    let query = syntax::Query::File(TEXT_OBJECTS.to_string());
    let captures = match syntax::captures(&query, range.start, range.end) {
        Ok(captures) => captures,
        Err(error) => return ed::message(&format!("text objects: {error}")),
    };
    let candidates = captures.into_iter().filter(|c| c.name == name && c.end > c.start);
    let found = match part {
        // The smallest one the dot is inside.
        ObjectPart::Inside | ObjectPart::Around => {
            candidates.filter(|c| c.start <= start && c.end >= end).min_by_key(|c| c.end - c.start)
        }
        ObjectPart::Next => candidates.filter(|c| c.start > start).min_by_key(|c| c.start),
        ObjectPart::Previous => candidates.filter(|c| c.start < start).max_by_key(|c| c.start),
    };
    match found {
        Some(capture) => set_dot(capture.start, capture.end - 1),
        None => ed::message(&format!(
            "no {name} here (text objects come from queries/<language>/{TEXT_OBJECTS}.scm)"
        )),
    }
}

fn select_line() {
    let (dot_start, dot_end) = (dot_start(), dot_end());
    let start = line_start(dot_start);
    let mut end = line_end(dot_end);
    if dot_start == start && dot_end == end && end + 1 < ed::len() {
        end = line_end(end + 1);
    }
    set_dot(start, end);
}

// ----- Editing -----

fn start_insert(pos: u32) {
    let _ = ed::set_mode("insert");
    set_dot(pos, pos);
}

fn insert_at_cursor(text: &str) {
    let pos = cursor();
    edit(pos, pos, text);
    let after = pos + char_count(text);
    set_dot(after, after);
}

/// Remove the current dot's text and return where it started.
fn delete_dot_text() -> u32 {
    let start = dot_start();
    edit(start, dot_end() + 1, "");
    let start = start.min(last());
    set_dot(start, start);
    start
}

fn open_line(below: bool) {
    let indent = leading_blanks(cursor());
    let indent_len = char_count(&indent);
    let pos = if below {
        let end = line_end(dot_end());
        edit(end, end, &format!("\n{indent}"));
        end + 1 + indent_len
    } else {
        let start = line_start(dot_start());
        edit(start, start, &format!("{indent}\n"));
        start + indent_len
    };
    start_insert(pos);
}

fn paste(after: bool) {
    let Some(text) = register_for_dot() else {
        ed::message("register is empty");
        return;
    };
    let linewise = text.ends_with('\n');
    let pos = match (after, linewise) {
        (true, true) => line_end(dot_end()) + 1,
        (true, false) => (dot_end() + 1).min(last()),
        (false, true) => line_start(dot_start()),
        (false, false) => dot_start(),
    };
    edit(pos, pos, &text);
    set_dot(pos, pos + char_count(&text).max(1) - 1);
}

/// Replace every character of the current dot, keeping the dot.
fn map_dot_text(f: impl Fn(char) -> char) {
    let dot = dot();
    let (start, end) = (dot_start(), dot_end() + 1);
    let mapped: String = ed::slice(start, end).chars().map(f).collect();
    edit(start, end, &mapped);
    set_dot(dot.anchor, dot.cursor);
}

fn upper(c: char) -> char {
    c.to_uppercase().next().unwrap_or(c)
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Indent or dedent every line touched by the current dot.
fn indent(indent: bool) {
    let first = line_start(dot_start());
    let dot_end = dot_end();
    let mut starts = Vec::new();
    let mut line = first;
    loop {
        starts.push(line);
        let end = line_end(line);
        if end >= dot_end || end + 1 >= ed::len() {
            break;
        }
        line = end + 1;
    }
    // Walk backwards so earlier line starts stay valid.
    for &start in starts.iter().rev() {
        if indent {
            if char_at(start) != '\n' {
                edit(start, start, INDENT);
            }
        } else {
            let spaces = (start..start + INDENT.len() as u32)
                .take_while(|&i| char_at(i) == ' ')
                .count() as u32;
            edit(start, start + spaces, "");
        }
    }
    let mut end = line_end(first);
    for _ in 1..starts.len() {
        end = line_end(end + 1);
    }
    set_dot(first, end);
}
