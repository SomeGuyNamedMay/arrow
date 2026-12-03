//! The session driven through the bundled plugins, key by key: core editing,
//! dots, the text-tools and files plugins, and syntax highlighting.

use super::*;
use crate::components::keys::{self, KeyPress};
use crate::components::menu;
use crate::components::text_editor::Selection;
use crate::syntax::Syntax;

/// The tests play the window's part: they drive the session's futures to
/// completion, one key at a time.
type App = Session;

fn block_on<F: Future>(future: F) -> F::Output {
    thread_local! {
        static RUNTIME: tokio::runtime::Runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a tokio runtime for the tests");
    }
    RUNTIME.with(|runtime| runtime.block_on(future))
}

pub(crate) fn app(text: &str) -> App {
    let mut app = block_on(Session::start(text, false));
    assert!(
        message(&app).starts_with("text-tools loaded"),
        "plugins should load cleanly: {}",
        message(&app)
    );
    // Tests open Rust files, and rust-analyzer indexing the project for each
    // would be slow; the LSP tests turn it back on.
    block_on(app.run_command("lsp-configure", Some(r#"{"rust": null}"#.to_string())));
    app
}

/// Type keys written in Kakoune notation, e.g. "wd", "itext<esc>".
fn type_keys(app: &mut App, keys: &str) {
    for chord in keys::parse_keys(keys).unwrap() {
        block_on(app.press(KeyPress {
            key: chord.key,
            alt: chord.alt,
            ctrl: chord.ctrl,
            shift: chord.shift,
        }));
    }
}

fn text(app: &App) -> String {
    let editor = app.core.editor.editor();
    editor.slice(0, editor.len())
}

fn selected(app: &App) -> String {
    let editor = app.core.editor.editor();
    let selection = editor.selection();
    editor.slice(selection.start(), selection.end() + 1)
}

fn message(app: &App) -> String {
    let message = app.core.editor.editor().message();
    message.unwrap_or_default().to_string()
}

fn position(app: &App) -> (usize, usize) {
    app.core.editor.editor().cursor_position()
}

/// The items in the open menu, in display order.
fn menu_items(app: &App) -> Vec<menu::MenuItem> {
    app.core.panels.menu().expect("a menu is open").matching_items().into_iter().cloned().collect()
}

fn menu_item(app: &App, label: &str) -> menu::MenuItem {
    menu_items(app)
        .into_iter()
        .find(|item| item.label == label)
        .unwrap_or_else(|| panic!("no menu item `{label}`"))
}

#[test]
fn files_opened_from_the_file_manager_are_highlighted() {
    let mut app = app("");
    app.syntax = Some(Syntax::new(crate::syntax::fixture_languages()).unwrap());
    type_keys(&mut app, "<space>f");
    for value in ["tests", "tests/fixtures", "tests/fixtures/syntax"] {
        highlight(&mut app, value);
        type_keys(&mut app, "l");
    }
    highlight(&mut app, "tests/fixtures/syntax/example.demo");
    type_keys(&mut app, "<ret>");
    assert_eq!(app.core.editor.editor().name(), "tests/fixtures/syntax/example.demo");
    assert!(text(&app).starts_with("let greeting"), "{}", text(&app));
    assert!(app.core.editor.highlighter().is_some(), "{}", message(&app));
}

#[test]
fn the_syntax_tree_follows_edits_made_through_plugins() {
    let mut app = app("let a = 1;\nlet b = 2;\n");
    app.syntax = Some(Syntax::new(crate::syntax::fixture_languages()).unwrap());
    app.core.editor.editor_mut().set_name("example.demo".into());
    // The first key picks the language; then edits at two dots, in insert
    // mode, in one batch the way the window sends them.
    type_keys(&mut app, ".");
    type_keys(&mut app, "f{ <esc>");
    assert_eq!(text(&app), "{ let a = 1;\n{ let b = 2;\n");
    let tree = app.syntax.as_ref().unwrap().tree(app.core.buffer_id).unwrap().root_node().to_sexp();
    assert!(tree.starts_with("(source_file (ERROR"), "unclosed blocks: {tree}");

    // Undo restores the whole text in one replace; the tree still matches.
    type_keys(&mut app, "z");
    assert_eq!(text(&app), "let a = 1;\nlet b = 2;\n");
    let tree = app.syntax.as_ref().unwrap().tree(app.core.buffer_id).unwrap().root_node().to_sexp();
    assert_eq!(
        tree,
        "(source_file (binding name: (identifier) (number)) (binding name: (identifier) (number)))"
    );

    type_keys(&mut app, "\"dflet c = \"done\";<esc>");
    assert_eq!(text(&app), "let c = \"done\";\n");
    let tree = app.syntax.as_ref().unwrap().tree(app.core.buffer_id).unwrap().root_node().to_sexp();
    assert_eq!(tree, "(source_file (binding name: (identifier) (string)))");
    assert!(app.core.editor.highlighter().is_some());
}

// ----- Core plugin: editing behaviour -----

#[test]
fn core_plugin_provides_modes_commands_and_bindings() {
    let mut app = app("");
    assert_eq!(app.core.editor.editor().mode(), "normal");
    assert!(app.core.registry.fallback("insert").is_some());
    // The command menu comes from core too, through the generic menu.
    type_keys(&mut app, ":");
    assert!(app.core.panels.menu().is_some());
    let items = menu_items(&app);
    assert!(items.len() > 60, "{} commands", items.len());
    assert_eq!(menu_item(&app, "command-menu").annotation, ":");
    assert_eq!(menu_item(&app, "quit").detail, "Close Arrow (app)");
    type_keys(&mut app, "<esc>");
    assert!(app.core.panels.menu().is_none());
}

#[test]
fn describe_bindings_lists_and_explains_every_binding() {
    let mut app = app("abc");
    type_keys(&mut app, "?");
    assert!(app.core.panels.menu().is_some());
    let items = menu_items(&app);
    // Normal-mode bindings come first, then insert mode (then plugins' own
    // modes, like the Claude panel's).
    assert_eq!(items[0].annotation, "normal");
    let first = |mode: &str| items.iter().position(|item| item.annotation == mode).unwrap();
    let last_normal = items.iter().rposition(|item| item.annotation == "normal").unwrap();
    assert!(last_normal < first("insert"));
    // Bindings from other plugins are listed and named.
    let sort = items
        .iter()
        .find(|item| item.label.ends_with("sort-lines"))
        .unwrap();
    assert!(sort.label.starts_with("<a-s>"), "{}", sort.label);
    assert!(sort.detail.ends_with("(text-tools)"), "{}", sort.detail);

    // Search by keys and command name (goto-line-start is also on <home>);
    // choosing explains the binding without running it.
    type_keys(&mut app, "mh<space>goto<ret>");
    assert!(app.core.panels.menu().is_none());
    assert_eq!(
        message(&app),
        "mh in normal mode runs goto-line-start: Go to the start of the line"
    );
    assert_eq!(text(&app), "abc\n");
}

#[test]
fn command_menu_lists_recent_commands_first() {
    let mut app = app("abc");
    type_keys(&mut app, ":select-line<ret>");
    assert_eq!(selected(&app), "abc\n");
    type_keys(&mut app, ":");
    assert_eq!(menu_items(&app)[0].label, "select-line");
    // A takes-char command chosen from the menu still waits for its character.
    type_keys(&mut app, "<c-backspace>replace-chars<ret>");
    assert_eq!(message(&app), "replace-chars: type a character");
    type_keys(&mut app, "z");
    assert_eq!(text(&app), "zzz\n");
}

#[test]
fn word_motion_selects_word_and_trailing_space() {
    let mut app = app("hello world");
    type_keys(&mut app, "o");
    assert_eq!(selected(&app), "hello ");
    type_keys(&mut app, "o");
    assert_eq!(selected(&app), "world");
    type_keys(&mut app, "<a-;>");
    assert_eq!(app.core.editor.editor().selection().cursor, 6);
}

#[test]
fn delete_word_and_undo() {
    let mut app = app("hello world");
    type_keys(&mut app, "od");
    assert_eq!(text(&app), "world\n");
    type_keys(&mut app, "z");
    assert_eq!(text(&app), "hello world\n");
    type_keys(&mut app, "Z");
    assert_eq!(text(&app), "world\n");
}

#[test]
fn insert_session_types_and_undoes_as_one_step() {
    let mut app = app("hello world");
    type_keys(&mut app, "ishi<esc>");
    assert_eq!(text(&app), "hi world\n");
    assert_eq!(app.core.editor.editor().mode(), "normal");
    type_keys(&mut app, "z");
    assert_eq!(text(&app), "hello world\n");
}

#[test]
fn insert_mode_newlines_keep_indent() {
    let mut app = app("    foo");
    type_keys(&mut app, "ebar<ret>baz<esc>");
    assert_eq!(text(&app), "    foo\n    bar\n    baz\n");
}

#[test]
fn line_selection_yank_and_paste() {
    let mut app = app("one\ntwo\nthree");
    type_keys(&mut app, "'");
    assert_eq!(selected(&app), "one\n");
    type_keys(&mut app, "'");
    assert_eq!(selected(&app), "one\ntwo\n");
    type_keys(&mut app, ";'yp");
    assert_eq!(text(&app), "one\ntwo\ntwo\nthree\n");
}

#[test]
fn replace_whole_buffer_with_yanked_line() {
    let mut app = app("one\ntwo");
    type_keys(&mut app, "\'y\"R");
    assert_eq!(text(&app), "one\n");
}

#[test]
fn vertical_motion_remembers_column() {
    let mut app = app("abcdef\nab\nabcdef");
    type_keys(&mut app, "mlj");
    assert_eq!(position(&app), (1, 2));
    type_keys(&mut app, "j");
    assert_eq!(position(&app), (2, 5));
    type_keys(&mut app, "hk");
    assert_eq!(position(&app), (1, 2));
}

#[test]
fn replace_chars_waits_for_a_character() {
    let mut app = app("abc");
    type_keys(&mut app, "Lr");
    assert_eq!(message(&app), "replace-chars: type a character");
    type_keys(&mut app, "x");
    assert_eq!(text(&app), "xxc\n");
    type_keys(&mut app, "\"~");
    assert_eq!(text(&app), "XXC\n");
}

#[test]
fn indent_and_dedent() {
    let mut app = app("a\nb");
    type_keys(&mut app, "''>");
    assert_eq!(text(&app), "    a\n    b\n");
    type_keys(&mut app, "<lt>");
    assert_eq!(text(&app), "a\nb\n");
}

#[test]
fn prefix_shows_hint_and_unknown_key_cancels() {
    let mut app = app("abc");
    type_keys(&mut app, "m");
    let hint = app.core.key_hint.clone().expect("a box of what can follow");
    assert_eq!(hint.title, "goto");
    let first = &hint.entries[0];
    assert_eq!((first.key.as_str(), first.prefix), ("h", false));
    assert!(first.description.to_lowercase().contains("start of the line"), "{first:?}");
    type_keys(&mut app, "z");
    assert!(app.core.key_hint.is_none(), "gone with the next key");
    assert_eq!(text(&app), "abc\n");

    // Space holds only the AI (Claude), the terminal, the file manager, the code lens and
    // buffers; everything else is in the command menu.
    type_keys(&mut app, "<space>");
    let hint = app.core.key_hint.clone().unwrap();
    let mut keys: Vec<&str> = hint.entries.iter().map(|e| e.key.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["I", "Y", "b", "f", "i", "k", "l", "n", "o", "t", "y"]);
    assert!(hint.entries.iter().all(|e| !e.prefix), "no longer sequences under Space");
    type_keys(&mut app, "<esc>");
    assert!(app.core.key_hint.is_none());
}

// ----- Dots -----

fn dots(app: &App) -> Vec<Selection> {
    app.core.editor.editor().dots().to_vec()
}

#[test]
fn dot_key_spawns_dots_below_and_edits_happen_at_every_dot() {
    let mut app = app("abc\ndef\nghi");
    type_keys(&mut app, "l..");
    assert_eq!(
        dots(&app),
        [Selection::point(1), Selection::point(5), Selection::point(9)]
    );
    type_keys(&mut app, "fX<esc>");
    assert_eq!(text(&app), "aXbc\ndXef\ngXhi\n");
    // The whole multi-dot insert undoes as one step.
    type_keys(&mut app, "z");
    assert_eq!(text(&app), "abc\ndef\nghi\n");
}

#[test]
fn spawning_past_the_last_line_says_so() {
    let mut app = app("abc\ndef");
    type_keys(&mut app, "..");
    assert_eq!(dots(&app).len(), 2);
    assert_eq!(message(&app), "no line below for a new dot");
}

#[test]
fn comma_removes_the_oldest_dot() {
    let mut app = app("abc\ndef\nghi");
    type_keys(&mut app, "..,");
    assert_eq!(dots(&app), [Selection::point(4), Selection::point(8)]);
    type_keys(&mut app, "d");
    assert_eq!(text(&app), "abc\nef\nhi\n");
    type_keys(&mut app, ",,");
    assert_eq!(dots(&app).len(), 1);
    assert_eq!(message(&app), "only one dot");
}

#[test]
fn dots_grow_into_selections() {
    let mut app = app("one two\nthree four");
    type_keys(&mut app, ".o");
    assert_eq!(
        dots(&app),
        [
            Selection {
                anchor: 0,
                cursor: 3
            },
            Selection {
                anchor: 8,
                cursor: 13
            }
        ]
    );
    type_keys(&mut app, "~");
    assert_eq!(text(&app), "ONE two\nTHREE four\n");
    // `s` changes the text of every dot.
    type_keys(&mut app, "sX<esc>");
    assert_eq!(text(&app), "Xtwo\nXfour\n");
}

#[test]
fn each_dot_pastes_its_own_yank() {
    let mut app = app("ab\ncd");
    type_keys(&mut app, ".yp");
    assert_eq!(text(&app), "aab\nccd\n");
}

#[test]
fn dots_that_meet_merge() {
    let mut app = app("abc\ndef");
    type_keys(&mut app, ".k");
    assert_eq!(dots(&app), [Selection::point(0)]);
}

// ----- text-tools plugin: commands, bindings and hooks -----

#[test]
fn plugin_command_runs_from_the_menu_and_undoes_in_one_step() {
    let mut app = app("b\na\nc");
    type_keys(&mut app, "\":sort-lines<ret>");
    assert!(app.core.panels.menu().is_none());
    assert_eq!(text(&app), "a\nb\nc\n");
    type_keys(&mut app, "z");
    assert_eq!(text(&app), "b\na\nc\n");
}

#[test]
fn plugin_key_bindings() {
    let mut app = app("two\none");
    type_keys(&mut app, "\"<a-s>");
    assert_eq!(text(&app), "one\ntwo\n");
    type_keys(&mut app, ":");
    let sort = menu_item(&app, "sort-lines");
    assert_eq!(sort.annotation, "<a-s>");
    assert!(sort.detail.ends_with("(text-tools)"), "{}", sort.detail);
}

#[test]
fn other_plugins_edits_keep_dots_in_place_and_undo_separately() {
    let mut app = app("ab\ncd\nef");
    // Dots on "c" and "e"; then text-tools duplicates the primary dot's line.
    type_keys(&mut app, "j.:duplicate-line<ret>");
    assert_eq!(text(&app), "ab\ncd\nef\nef\n");
    // The older dot is still on "c".
    assert_eq!(dots(&app)[0], Selection::point(3));
    type_keys(&mut app, "'");
    type_keys(&mut app, "z");
    assert_eq!(text(&app), "ab\ncd\nef\n");
}

// ----- files plugin: the tree menu -----

/// Move the file manager's highlight down to the node with this value.
fn highlight(app: &mut App, value: &str) {
    for _ in 0..50 {
        if app.core.panels.tree().and_then(|tree| tree.highlighted_value()) == Some(value) {
            return;
        }
        type_keys(app, "j");
    }
    panic!("`{value}` not found in the file manager");
}

#[test]
fn file_manager_browses_and_opens_files() {
    let mut app = app("scratch");
    type_keys(&mut app, "<space>f");
    assert!(app.core.panels.tree().is_some());
    // The open buffers come first, then directories sorted by name; hidden
    // ones like .git are left out.
    assert_eq!(app.core.panels.tree().and_then(|tree| tree.highlighted_value()), Some("/buffers"));
    type_keys(&mut app, "j");
    assert_eq!(app.core.panels.tree().and_then(|tree| tree.highlighted_value()), Some("assets"));
    type_keys(&mut app, "j");
    assert_eq!(app.core.panels.tree().and_then(|tree| tree.highlighted_value()), Some("plugins"));

    highlight(&mut app, "src");
    type_keys(&mut app, "l");
    highlight(&mut app, "src/main.rs");
    // h goes back up and l returns to the same place.
    type_keys(&mut app, "hl");
    assert_eq!(app.core.panels.tree().and_then(|tree| tree.highlighted_value()), Some("src/main.rs"));

    type_keys(&mut app, "<ret>");
    assert!(app.core.panels.tree().is_none());
    assert!(text(&app).starts_with("//! Arrow"), "{}", &text(&app)[..40]);
    assert_eq!(app.core.editor.editor().name(), "src/main.rs");
    assert_eq!(message(&app), "opened src/main.rs");

    // The file has a buffer of its own; the scratch buffer is still there.
    assert_eq!(buffer_names(&app), ["*scratch*", "src/main.rs"]);
}

#[test]
fn file_manager_closes_with_escape_and_only_it_can_read_files() {
    let mut app = app("");
    type_keys(&mut app, "<space>f<esc>");
    assert!(app.core.panels.tree().is_none());
    // Plugins without file access can't open files: the command belongs to
    // the files plugin, which runs it in its own sandbox.
    type_keys(&mut app, ":open-file<ret>");
    assert!(message(&app).contains("needs an argument"), "{}", message(&app));
}

// ----- Buffers -----

fn buffer_names(app: &App) -> Vec<String> {
    app.core.buffers().into_iter().map(|b| b.name).collect()
}

/// Run a command the way a key binding would, with everything that follows.
fn run(app: &mut App, name: &str, arg: &str) {
    block_on(async {
        let before = app.observe();
        app.run_command(name, Some(arg.to_string())).await;
        app.emit_changes(before);
        app.follow_up().await;
        app.expand_trees().await;
        app.update_syntax();
    });
}

#[test]
fn switching_buffers_keeps_each_ones_text_dots_and_undo() {
    let mut app = app("scratch");
    type_keys(&mut app, "fone <esc>");
    assert_eq!(text(&app), "one scratch\n");

    run(&mut app, "open-file", "Cargo.toml");
    assert_eq!(message(&app), "opened Cargo.toml");
    assert!(text(&app).starts_with("[package]"));
    // Opening a file isn't an undoable edit of the buffer it opened in, and
    // undo here doesn't reach the scratch buffer's history.
    let file = text(&app);
    type_keys(&mut app, "z");
    assert_eq!(text(&app), file);

    type_keys(&mut app, "lftwo<esc>");
    let edited = text(&app);
    assert!(edited.starts_with("[two"), "{edited}");

    // Back to the scratch buffer: its text and history are as they were left.
    run(&mut app, "switch-buffer", "0");
    assert_eq!(message(&app), "switched to *scratch*");
    assert_eq!(text(&app), "one scratch\n");
    type_keys(&mut app, "z");
    assert_eq!(text(&app), "scratch\n");

    // Opening the file again switches to its buffer, unsaved edit and all.
    run(&mut app, "open-file", "Cargo.toml");
    assert_eq!(message(&app), "switched to Cargo.toml");
    assert_eq!(text(&app), edited);
    assert_eq!(buffer_names(&app), ["*scratch*", "Cargo.toml"]);
    type_keys(&mut app, "z");
    assert_eq!(text(&app), file, "its own undo history came back with it");
}

#[test]
fn buffers_are_switched_from_the_tree_menus() {
    let mut app = app("scratch");
    run(&mut app, "open-file", "Cargo.toml");

    // <space>b lists the open buffers; choosing one switches to it.
    type_keys(&mut app, "<space>b");
    assert!(app.core.panels.tree().is_some());
    highlight(&mut app, "0");
    type_keys(&mut app, "<ret>");
    assert!(app.core.panels.tree().is_none());
    assert_eq!(app.core.buffer_id, 0);
    assert_eq!(text(&app), "scratch\n");

    // The file manager's first entry holds them too.
    type_keys(&mut app, "<space>f");
    highlight(&mut app, "/buffers");
    type_keys(&mut app, "l");
    highlight(&mut app, "/buffers/1");
    type_keys(&mut app, "<ret>");
    assert_eq!(app.core.editor.editor().name(), "Cargo.toml");
    assert_eq!(message(&app), "switched to Cargo.toml");
}

#[test]
fn closing_a_buffer_shows_another_and_keeps_the_last() {
    let mut app = app("scratch");
    run(&mut app, "open-file", "Cargo.toml");
    type_keys(&mut app, "<space>k");
    assert_eq!(message(&app), "closed Cargo.toml; now in *scratch*");
    assert_eq!(buffer_names(&app), ["*scratch*"]);
    type_keys(&mut app, "<space>k");
    assert_eq!(message(&app), "files: can't close the only buffer");
    assert_eq!(text(&app), "scratch\n");
}

// ----- Many dots and big buffers -----

#[test]
fn hundreds_of_dots_edit_merge_and_undo_together() {
    let lines = 300;
    let original: String = (0..lines).map(|i| format!("line {i}\n")).collect();
    let mut app = app(&original);
    // A dot on every line.
    type_keys(&mut app, &".".repeat(lines - 1));
    assert_eq!(app.core.editor.editor().dots().len(), lines);

    type_keys(&mut app, "f> <esc>");
    let edited = text(&app);
    assert!(edited.lines().all(|line| line.starts_with("> line ")), "{}", &edited[..60]);

    // Selecting every line merges all the dots into one.
    type_keys(&mut app, "\"");
    assert_eq!(app.core.editor.editor().dots().len(), 1);

    // One undo step takes the whole insert back, at every dot.
    type_keys(&mut app, "z");
    assert_eq!(text(&app), original);
}

#[test]
fn undo_on_a_large_buffer_restores_it_exactly() {
    let original: String = (0..20_000).map(|i| format!("{i:>8} some text on this line\n")).collect();
    let mut app = app(&original);
    type_keys(&mut app, "mnfdone<esc>'d");
    assert_ne!(text(&app), original);
    // Motions don't make undo steps; the two edits are one each.
    type_keys(&mut app, "jjkkzz");
    assert_eq!(text(&app), original);
    type_keys(&mut app, "Z");
    assert!(text(&app).ends_with("done\n"));
}

// ----- Programs plugins run -----

/// Play the window's part for programs' output and plugins' timers: hand
/// whatever has arrived (or is due) to the session, until `done` or a timeout.
fn deliver_until(app: &mut App, done: impl Fn(&App) -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(20) {
        let mut events = Vec::new();
        while let Ok(event) = app.process_events.as_mut().unwrap().try_recv() {
            events.push(External::Process(event));
        }
        if app.core.timers.next().is_some_and(|due| due <= std::time::Instant::now()) {
            events.push(External::Timers);
        }
        if !events.is_empty() {
            block_on(app.deliver(events));
        }
        if done(app) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

/// Removes a file when dropped, even if the test fails.
struct RemoveOnDrop(&'static str);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

#[test]
fn the_git_plugin_runs_git_and_opens_a_changed_file() {
    if std::process::Command::new("git").arg("--version").output().is_err() {
        eprintln!("git isn't installed; skipping");
        return;
    }
    // An untracked file, so there's a change to list however clean the
    // checkout is. (`target/` is ignored by git, so it has to be at the top.)
    let marker = "arrow-git-plugin-test.tmp";
    std::fs::write(marker, "marked\n").unwrap();
    let _remove = RemoveOnDrop(marker);

    let mut app = app("");
    type_keys(&mut app, ":git-status<ret>");
    // The command returns at once; git's output arrives afterwards, as the
    // status panel's rows.
    assert!(
        deliver_until(&mut app, |app| list_labels(app).iter().any(|l| l == marker)),
        "{:?}",
        list_labels(&app)
    );
    assert!(list_labels(&app).iter().any(|l| l.starts_with("Untracked (")));
    // Its program is forgotten once it has exited.
    assert!(app.core.processes.owner(1).is_none());

    // Enter on a row runs `git-open` with its value: the file opens,
    // through the files plugin's command.
    run(&mut app, "git-open", &format!("N\t{marker}"));
    assert_eq!(app.core.editor.editor().name(), marker);
    assert_eq!(text(&app), "marked\n");
}

// ----- Panels, and the markdown preview plugin -----

use crate::plugins::Content;
use crate::plugins::ui_types::{BoxStyle, Placement, TextSize, WidgetKind};
use crate::plugins::{Scroll, UiAction, UiEvent};

const EXAMPLE_MD: &str = "tests/fixtures/markdown/example.md";

/// The one panel open, as (id, its widgets).
fn only_panel(app: &App) -> (u32, Vec<crate::plugins::ui_types::Widget>) {
    let panels: Vec<_> = app.core.panels.iter().collect();
    assert_eq!(panels.len(), 1, "one panel open");
    match &panels[0].content {
        Content::Widgets(widgets) => (panels[0].id, widgets.clone()),
        _ => panic!("a widget panel"),
    }
}

/// All the text a panel's widgets show, one text widget per line.
fn panel_text(widgets: &[crate::plugins::ui_types::Widget]) -> String {
    widgets
        .iter()
        .filter_map(|w| match &w.kind {
            WidgetKind::Text(block) => Some(block.spans.iter().map(|s| s.text.as_str()).collect::<String>()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn ui(app: &mut App, panel: u32, action: UiAction) {
    let event = UiEvent {
        panel,
        widget: "w1".to_string(),
        action,
    };
    block_on(app.deliver(vec![External::Ui(event)]));
}

#[test]
fn the_markdown_preview_renders_the_buffer_and_follows_edits() {
    let mut app = app("");
    run(&mut app, "open-file", EXAMPLE_MD);
    type_keys(&mut app, ":markdown-preview<ret>");
    let (panel, widgets) = only_panel(&app);
    let spec = &app.core.panels.get(panel).unwrap().spec;
    assert_eq!((spec.title.as_str(), spec.placement, spec.size), ("preview", Placement::Right, 45));

    // Each kind of block comes out as the widget it should.
    let heading = widgets.iter().find_map(|w| match &w.kind {
        WidgetKind::Text(block) if block.size == TextSize::Largest => Some(block),
        _ => None,
    });
    assert_eq!(heading.unwrap().spans[0].text, "Example");
    let text = panel_text(&widgets);
    for expected in ["•", "one", "1.", "2.", "second", "fn main() {}", "quoted", "a", "2"] {
        assert!(text.lines().any(|line| line.contains(expected)), "{expected:?} in:\n{text}");
    }
    let frames: Vec<BoxStyle> = widgets
        .iter()
        .filter_map(|w| match w.kind {
            WidgetKind::Column(style) if style != BoxStyle::Plain => Some(style),
            _ => None,
        })
        .collect();
    assert_eq!(frames, [BoxStyle::Code, BoxStyle::Quote, BoxStyle::Card]);
    let link = widgets.iter().find_map(|w| match &w.kind {
        WidgetKind::Text(block) => block.spans.iter().find(|s| s.link.is_some()),
        _ => None,
    });
    assert_eq!(link.unwrap().link.as_deref(), Some("other.md"));
    // Every widget's parent comes before it.
    for (i, widget) in widgets.iter().enumerate() {
        if let Some(parent) = &widget.parent {
            assert!(widgets[..i].iter().any(|w| &w.id == parent), "{} before its parent", widget.id);
        }
    }

    // Typing in the buffer redraws the preview.
    type_keys(&mut app, "mkllfnew <esc>");
    let (_, widgets) = only_panel(&app);
    assert!(panel_text(&widgets).starts_with("new Example"), "{}", panel_text(&widgets));
    assert!(app.core.panels.get(panel).unwrap().revision > 0);

    // Clicking the link opens the other file, and the preview follows.
    ui(&mut app, panel, UiAction::LinkClicked("other.md".into()));
    assert_eq!(app.core.editor.editor().name(), "tests/fixtures/markdown/other.md");
    let (_, widgets) = only_panel(&app);
    assert!(panel_text(&widgets).starts_with("Other page"), "{}", panel_text(&widgets));

    // A buffer that isn't Markdown gets a note instead.
    run(&mut app, "switch-buffer", "0");
    let (_, widgets) = only_panel(&app);
    assert!(panel_text(&widgets).contains("isn't a Markdown file"));

    // The same key closes it.
    type_keys(&mut app, ":markdown-preview<ret>");
    assert_eq!(app.core.panels.iter().count(), 0);
}

#[test]
fn panels_take_the_keys_scroll_and_close() {
    let mut app = app("");
    run(&mut app, "open-file", EXAMPLE_MD);
    type_keys(&mut app, ":markdown-preview<ret>");
    let (panel, _) = only_panel(&app);
    let text_before = text(&app);

    // Ctrl-w gives the panel the keys; unbound keys scroll it, and never
    // reach the editor.
    type_keys(&mut app, "<c-w>");
    assert_eq!(app.core.panels.focused_id(), Some(panel));
    type_keys(&mut app, "jjdG");
    assert_eq!(
        app.core.panels.take_scrolls(),
        [(panel, Scroll::Lines(1.0)), (panel, Scroll::Lines(1.0)), (panel, Scroll::Bottom)]
    );
    assert_eq!(text(&app), text_before, "the d went nowhere");

    // Esc gives the keys back; then they edit again.
    type_keys(&mut app, "<esc>");
    assert_eq!(app.core.panels.focused_id(), None);

    // q closes the focused panel, and the plugin hears of it: :markdown-preview opens
    // a new one rather than closing a panel that's gone.
    type_keys(&mut app, "<c-w>q");
    assert_eq!(app.core.panels.iter().count(), 0);
    type_keys(&mut app, ":markdown-preview<ret>");
    let (reopened, _) = only_panel(&app);
    assert_ne!(reopened, panel);

    // Clicking a panel gives it the keys, and clicking the editor takes them
    // back; k scrolls up.
    block_on(app.deliver(vec![External::Focus(Some(reopened))]));
    assert_eq!(app.core.panels.focused_id(), Some(reopened));
    type_keys(&mut app, "k");
    assert_eq!(app.core.panels.take_scrolls(), [(reopened, Scroll::Lines(-1.0))]);
    block_on(app.deliver(vec![External::Focus(None)]));
    assert_eq!(app.core.panels.focused_id(), None);
    // A click on a panel that has since closed changes nothing.
    block_on(app.deliver(vec![External::Focus(Some(9999))]));
    assert_eq!(app.core.panels.focused_id(), None);

    // A `closed` event (what q sends) works the same way from anywhere.
    ui(&mut app, reopened, UiAction::Closed);
    assert_eq!(app.core.panels.iter().count(), 0);
    type_keys(&mut app, ":markdown-preview<ret>");
    assert_eq!(app.core.panels.iter().count(), 1);
}

// ----- The config plugin -----

/// `plugins/config-example`, built by `build.rs`.
const EXAMPLE_CONFIG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/config_example.wasm"));

#[test]
fn the_bundled_themes_are_rose_pine_and_catppuccin() {
    let app = block_on(Session::start("", false));
    let names: Vec<_> = app.core.themes.names().collect();
    assert_eq!(
        names,
        [
            "catppuccin-frappe",
            "catppuccin-latte",
            "catppuccin-macchiato",
            "catppuccin-mocha",
            "rose-pine",
            "rose-pine-dawn",
            "rose-pine-moon",
        ]
    );
    // Rosé Pine Dawn is the default, and sets every slot just as the host's
    // own defaults (shown while plugins load) do, syntax included.
    assert_eq!(app.core.themes.palette(), crate::theme::Palette::DEFAULT);
    assert_eq!(app.core.themes.problem(), None);
    let defaults = crate::syntax::default_syntax_colors();
    assert_eq!(app.core.settings.syntax_colors.len(), defaults.len());
    for (capture, color) in &app.core.settings.syntax_colors {
        assert_eq!(defaults.get(capture), Some(color), "{capture}");
    }
}

#[test]
fn the_config_plugin_sets_everything() {
    let mut app = block_on(Session::start_configured("", EXAMPLE_CONFIG));
    assert!(app.core.config_plugin.is_some());
    assert!(message(&app).starts_with("text-tools loaded"), "no errors: {}", message(&app));

    // Rosé Pine Dawn, and a theme of its own on offer.
    assert_eq!(app.core.themes.palette().editor_background, iced::Color::from_rgb8(0xfa, 0xf4, 0xed));
    assert!(app.core.themes.names().any(|name| name == "my-dawn"));
    // Languages.
    let settings = &app.core.settings;
    assert_eq!(settings.languages[0].name, "rust");
    assert_eq!(settings.languages[0].extensions, ["rs"]);
    // The terminal.
    assert_eq!(settings.terminal.rows, 14);
    assert!(settings.terminal_revision > 0);
    // The status bar.
    assert_eq!(app.core.status.layout.left, ["mode", "git.branch", "file"]);
    // Permissions, for a plugin that isn't loaded yet.
    assert!(settings.permissions["proof"].allows("coqtop"));
    // Key bindings, made after the bundled plugins'.
    type_keys(&mut app, "<c-p>");
    assert!(app.core.panels.menu().is_some(), "Ctrl-p opens the command menu");
}

// ----- The status bar -----

#[test]
fn the_git_plugin_shows_the_branch_and_clicking_it_runs_git_status() {
    let Ok(output) = std::process::Command::new("git").args(["rev-parse", "--abbrev-ref", "HEAD"]).output()
    else {
        eprintln!("git isn't installed; skipping");
        return;
    };
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let mut app = app("");
    // The plugin asked git at startup; its answer arrives as output.
    assert!(deliver_until(&mut app, |app| app.core.status.get("git.branch").is_some()));
    let segment = &app.core.status.get("git.branch").unwrap().spec;
    // "⎇ main", maybe with "↑2 ↓1" after it.
    assert!(segment.text[0].text.contains(&branch), "{:?} for {branch}", segment.text[0].text);
    assert_eq!(segment.on_click.as_deref(), Some("git-status"));

    // A click runs its command, as if typed: the status panel opens.
    block_on(app.deliver(vec![External::Run("git-status".into())]));
    assert!(app.core.panels.iter().any(|p| matches!(p.content, crate::plugins::Content::List(_))));
}

/// The labels of the key-driven list in the focused panel.
fn list_labels(app: &App) -> Vec<String> {
    let panels = &app.core.panels;
    let focused = panels.focused_id().and_then(|id| panels.get(id));
    match focused.map(|p| &p.content) {
        Some(crate::plugins::Content::List(list)) => list.labels(),
        _ => Vec::new(),
    }
}

#[test]
fn the_git_status_panel_is_a_list_driven_by_keys() {
    let mut app = app("");
    if !deliver_until(&mut app, |app| app.core.status.get("git.branch").is_some()) {
        return eprintln!("not a git repository here; skipping");
    }
    type_keys(&mut app, ":git-status<ret>");
    assert!(deliver_until(&mut app, |app| list_labels(app).iter().any(|l| l.starts_with("Head: "))), "{:?}", list_labels(&app));
    // Its keys: c opens the commit panel, with the cursor in the message box.
    type_keys(&mut app, "c");
    let commit = app.core.panels.iter().find(|p| p.spec.title == "commit").map(|p| p.id);
    assert!(commit.is_some(), "the commit panel opens");
    assert_eq!(app.core.panels.take_input_focus(), [(commit.unwrap(), "message".to_string())]);
    type_keys(&mut app, "<esc>q");
}

#[test]
fn changes_are_marked_in_the_gutter_and_can_be_reset() {
    let mut app = app("");
    if !deliver_until(&mut app, |app| app.core.status.get("git.branch").is_some()) {
        return eprintln!("not a git repository here; skipping");
    }
    // LICENSE is committed and never edited by Arrow's work.
    run(&mut app, "open-file", "LICENSE");
    let original = text(&app);
    type_keys(&mut app, "mkEa new first line<esc>");
    let signed = |app: &App| app.core.editor.editor().decorations().has_signs();
    assert!(deliver_until(&mut app, signed), "the added line gets a sign");
    let looks = app.core.editor.editor().decorations().line_looks(app.core.editor.editor().rope());
    assert_eq!(looks[&0].sign.as_ref().map(|s| s.text.as_str()), Some("+"));

    // git-reset-hunk puts it back as it's staged.
    type_keys(&mut app, "mk:git-reset-hunk<ret>");
    assert_eq!(text(&app), original);
    assert!(deliver_until(&mut app, |app| !signed(app)), "and the sign goes");
}

#[test]
fn files_reload_from_disk_unless_changed_in_the_editor() {
    let dir = test_dir("reload");
    let (a, b) = (format!("{dir}/a.txt"), format!("{dir}/b.txt"));
    std::fs::write(&a, "one\n").unwrap();
    std::fs::write(&b, "two\n").unwrap();
    let mut app = app("");
    run(&mut app, "open-file", &b);
    type_keys(&mut app, "fedited <esc>");
    run(&mut app, "open-file", &a);
    // Both change on disk (a formatter, a git checkout…).
    std::fs::write(&a, "ONE\n").unwrap();
    std::fs::write(&b, "TWO\n").unwrap();
    run(&mut app, "reload-all", "");
    assert_eq!(text(&app), "ONE\n");
    assert!(!modified(&app), "it matches its file again");
    assert_eq!(message(&app), "reloaded 1 changed file");
    // b has unsaved changes, so it's left alone; `reload !` throws them away.
    run(&mut app, "open-file", &b);
    assert_eq!(text(&app), "edited two\n");
    run(&mut app, "reload", "");
    assert!(message(&app).contains("unsaved changes"), "{}", message(&app));
    run(&mut app, "reload", "!");
    assert_eq!(text(&app), "TWO\n");
}

#[test]
fn open_file_can_go_to_a_line_and_column() {
    let mut app = app("");
    run(&mut app, "open-file", "src/main.rs:3:4");
    assert_eq!(app.core.editor.editor().name(), "src/main.rs");
    assert_eq!(app.core.editor.editor().cursor_position(), (2, 3));
    run(&mut app, "open-file", "src/main.rs:1");
    assert_eq!(app.core.editor.editor().cursor_position(), (0, 0));
}

#[test]
fn a_disabled_plugins_segments_go_with_it() {
    use crate::plugins::{Segment, Side};
    let mut app = app("");
    let segment = Segment {
        id: "count".into(),
        text: Vec::new(),
        side: Side::Left,
        priority: 0,
        buffer: None,
        on_click: None,
    };
    app.core.status.set(1, "text-tools", segment).unwrap();
    assert!(app.core.status.get("text-tools.count").is_some());
    app.core.status.remove_all_of(1);
    assert!(app.core.status.get("text-tools.count").is_none());
}

// ----- The terminal (owned by the window; the session only asks for it) -----

fn keys(keys: &str) -> Vec<KeyPress> {
    keys::parse_keys(keys)
        .unwrap()
        .into_iter()
        .map(|chord| KeyPress {
            key: chord.key,
            alt: chord.alt,
            ctrl: chord.ctrl,
            shift: chord.shift,
        })
        .collect()
}

#[test]
fn keys_after_a_terminal_request_are_handed_back_to_the_window() {
    let mut app = app("");
    // Ctrl-t works in insert mode too; what follows it is for the shell.
    let rest = block_on(app.press_all(keys("fab<c-t>ls<ret>")));
    assert_eq!(rest, keys("ls<ret>"));
    assert_eq!(app.terminal_request, Some(TerminalRequest::Focus));
    assert_eq!(text(&app), "ab\n");

    app.terminal_request = None;
    let rest = block_on(app.press_all(keys("<esc><a-t>x")));
    assert_eq!(rest, keys("x"));
    assert_eq!(app.terminal_request, Some(TerminalRequest::Toggle));

    // Without a request every key is handled.
    app.terminal_request = None;
    assert!(block_on(app.press_all(keys("hl"))).is_empty());
}

#[test]
fn terminal_with_a_command_line_asks_the_window_to_run_it() {
    // What code lenses' "Run" uses.
    let mut app = app("");
    run(&mut app, "terminal", "cargo test --lib");
    assert_eq!(app.terminal_request, Some(TerminalRequest::Run("cargo test --lib".to_string())));
    // Without one (or with only spaces) it just opens the terminal.
    app.terminal_request = None;
    run(&mut app, "terminal", "  ");
    assert_eq!(app.terminal_request, Some(TerminalRequest::Focus));
}

// ----- Writing -----

/// An empty directory for one test's files, inside the working directory (the
/// only place buffers can be written) and under `target/`, which git ignores.
fn test_dir(name: &str) -> String {
    let dir = format!("target/arrow-test-writes/{name}");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn modified(app: &App) -> bool {
    app.core.editor.editor().is_modified()
}

#[test]
fn writing_saves_the_buffer_to_its_file() {
    let dir = test_dir("save");
    let path = format!("{dir}/notes.txt");
    std::fs::write(&path, "first line\n").unwrap();
    let mut app = app("");
    run(&mut app, "open-file", &path);
    assert!(!modified(&app), "a freshly opened file has no unsaved changes");

    type_keys(&mut app, "fsecond <esc>");
    assert!(modified(&app));
    let listed = app.core.buffers().into_iter().find(|b| b.name == path).unwrap();
    assert!(listed.modified);

    type_keys(&mut app, "<c-s>");
    assert_eq!(message(&app), format!("wrote {path}"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "second first line\n");
    assert!(!modified(&app));
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert_eq!(left.len(), 1, "no temporary file is left behind");

    // Undoing past the save makes it differ from the file again.
    type_keys(&mut app, "z");
    assert!(modified(&app));
}

#[test]
fn writing_needs_a_file_inside_the_working_directory() {
    let dir = test_dir("save-as");
    let mut app = app("hello");
    assert!(!modified(&app), "startup edits don't count as unsaved");
    type_keys(&mut app, "<c-s>");
    assert!(message(&app).contains("isn't a file"), "{}", message(&app));

    // Given a path, the buffer is written there and takes its name.
    let path = format!("{dir}/hello.txt");
    run(&mut app, "write", &path);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello\n");
    assert_eq!(app.core.editor.editor().name(), path);

    run(&mut app, "write", "../arrow-outside.txt");
    assert!(message(&app).contains("outside the working directory"), "{}", message(&app));
    assert!(!std::path::Path::new("../arrow-outside.txt").exists());
}

#[test]
fn buffers_with_unsaved_changes_need_discarding_to_close() {
    let mut app = app("scratch");
    run(&mut app, "open-file", "Cargo.toml");
    type_keys(&mut app, "fx<esc>");
    type_keys(&mut app, "<space>k");
    assert!(message(&app).contains("unsaved changes"), "{}", message(&app));
    assert_eq!(buffer_names(&app), ["*scratch*", "Cargo.toml"]);

    run(&mut app, "discard-buffer", "");
    assert_eq!(message(&app), "closed Cargo.toml; now in *scratch*");
    assert_eq!(buffer_names(&app), ["*scratch*"]);
}

#[test]
fn each_buffer_keeps_its_own_highlighting() {
    let mut app = app("scratch");
    app.syntax = Some(Syntax::new(crate::syntax::fixture_languages()).unwrap());
    run(&mut app, "open-file", "tests/fixtures/syntax/example.demo");
    let demo = app.core.buffer_id;
    assert!(app.core.editor.highlighter().is_some());

    run(&mut app, "switch-buffer", "0");
    assert!(app.core.editor.highlighter().is_none(), "the scratch buffer has no language");
    run(&mut app, "switch-buffer", &demo.to_string());
    assert!(app.core.editor.highlighter().is_some());
    // Edits after switching back still update the same buffer's tree.
    type_keys(&mut app, "\"dflet z = 0;<esc>");
    let tree = app.syntax.as_ref().unwrap().tree(demo).unwrap().root_node().to_sexp();
    assert_eq!(tree, "(source_file (binding name: (identifier) (number)))");
}

#[test]
fn event_hooks_see_commands_and_changes() {
    let mut app = app("one");
    type_keys(&mut app, ":duplicate-line<ret>:plugin-stats<ret>");
    let stats = message(&app);
    // Opening the menu (command-menu) and choosing from it (execute-command,
    // which then runs the chosen command) are commands too, twice here, and
    // so is the test setup's lsp-configure.
    assert!(
        stats.starts_with("seen: 6 commands (last: execute-command), 1 buffer changes"),
        "{stats}"
    );
}

// ----- Decorations: inline Markdown and conceal -----

/// Each concealed piece of the current buffer: (the text, what's drawn instead).
fn concealed(app: &App) -> Vec<(String, String)> {
    let editor = app.core.editor.editor();
    editor
        .decorations()
        .touching(0, editor.len())
        .filter_map(|d| Some((editor.slice(d.start, d.end), d.conceal.clone()?)))
        .collect()
}

#[test]
fn markdown_buffers_are_previewed_inline() {
    let mut app = app("");
    run(&mut app, "open-file", EXAMPLE_MD);
    let hidden = concealed(&app);
    for piece in [("# ", ""), ("*", ""), ("**", ""), ("`", ""), ("[", ""), ("](other.md)", ""), ("-", "•")] {
        let piece = (piece.0.to_string(), piece.1.to_string());
        assert!(hidden.contains(&piece), "{piece:?} in {hidden:?}");
    }
    let editor = app.core.editor.editor();
    let lines = editor.decorations().line_looks(editor.rope());
    assert_eq!(lines[&0].scale, 1.6, "the heading is bigger");
    assert!(lines.values().any(|look| look.code_background), "the code block is shaded");

    // Typing keeps them up to date: a new heading at the top.
    type_keys(&mut app, "mkE## More<esc>");
    let editor = app.core.editor.editor();
    assert_eq!(editor.decorations().line_looks(editor.rope())[&0].scale, 1.4);

    // Off, and they're gone.
    run(&mut app, "markdown-inline", "");
    assert!(concealed(&app).is_empty());
}

#[test]
fn conceal_follows_each_languages_query() {
    let mut app = app("");
    app.syntax = Some(Syntax::new(crate::syntax::fixture_languages()).unwrap());
    run(&mut app, "open-file", "tests/fixtures/syntax/example.demo");
    let lets = concealed(&app).into_iter().filter(|piece| piece == &("let".to_string(), "λ".to_string())).count();
    assert_eq!(lets, 2, "{:?}", concealed(&app));

    // A new binding, made by typing: queried again from the new tree.
    type_keys(&mut app, "mjelet arrow = 1;<esc>");
    let hidden = concealed(&app);
    assert!(hidden.contains(&("arrow".to_string(), "→".to_string())), "{hidden:?}");
    let editor = app.core.editor.editor();
    let arrow = editor.decorations().touching(0, editor.len()).find(|d| d.conceal.as_deref() == Some("→")).unwrap();
    assert!(arrow.pad, "padded by default");
    assert!(message(&app).is_empty(), "no errors: {}", message(&app));

    // Only for buffers with a language and a query.
    run(&mut app, "open-file", "Cargo.toml");
    assert!(concealed(&app).is_empty());
}

#[test]
fn the_claude_panel_is_driven_from_the_keyboard() {
    let mut app = app("");
    let open = |app: &App| app.core.panels.iter().count();
    type_keys(&mut app, "<space>i");
    assert_eq!(open(&app), 1, "Space i opens the panel");
    assert!(app.core.panels.focused_id().is_some(), "with the keys");
    // The panel's keys, with nothing sent yet.
    type_keys(&mut app, "r");
    assert_eq!(message(&app), "claude: nothing sent yet");
    type_keys(&mut app, "y");
    assert_eq!(message(&app), "claude: nothing is waiting for you");
    type_keys(&mut app, "o");
    assert_eq!(message(&app), "claude: no edit is waiting");
    // Auto mode is the default, and t switches to asking first and back.
    let mode_line = |app: &App| {
        let text = panel_text(&only_panel(app).1);
        text.lines().find(|line| line.starts_with("Auto mode") || line.starts_with("Asking first")).unwrap().to_string()
    };
    assert!(mode_line(&app).starts_with("Auto mode"), "{}", mode_line(&app));
    type_keys(&mut app, "t");
    assert_eq!(message(&app), "claude: asking first");
    assert!(mode_line(&app).starts_with("Asking first"), "{}", mode_line(&app));
    type_keys(&mut app, "t");
    assert_eq!(message(&app), "claude: auto mode");
    // Esc gives the editor the keys back; Space I hides and shows it.
    type_keys(&mut app, "<esc>");
    assert!(app.core.panels.focused_id().is_none());
    type_keys(&mut app, "<space>I");
    assert_eq!(open(&app), 0);
    type_keys(&mut app, "<space>I");
    assert_eq!(open(&app), 1);
    // And from the editor, the same answers.
    type_keys(&mut app, "<esc><space>n");
    assert_eq!(message(&app), "claude: nothing is waiting for you");
}

// ----- Language servers -----

/// Wait for something that may take a language server a while.
fn wait_long(app: &mut App, seconds: u64, done: impl Fn(&App) -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(seconds) {
        if deliver_until(app, &done) {
            return true;
        }
    }
    false
}

#[test]
#[ignore = "runs rust-analyzer on this project, which takes a while; run with --ignored"]
fn rust_analyzer_works_through_the_lsp_plugin() {
    let mut app = app("");
    // The default server, without building anything.
    let quick = r#"{"rust": {"command": "rust-analyzer", "extensions": ["rs"], "initialization_options":
        {"checkOnSave": false, "cargo": {"buildScripts": {"enable": false}}, "procMacro": {"enable": false}}}}"#;
    run(&mut app, "lsp-configure", quick);
    run(&mut app, "open-file", "src/config.rs:8:8");

    // Hover on `user_config_dir`: its doc comment, in a panel. Ask again
    // every few seconds until the server has indexed enough to answer.
    let documented = |app: &App| app.core.panels.iter().any(|p| p.spec.title == "documentation");
    let mut answered = false;
    for _ in 0..60 {
        run(&mut app, "lsp-hover", "");
        if deliver_until(&mut app, documented) {
            answered = true;
            break;
        }
    }
    assert!(answered, "no hover: {}", message(&app));

    // The symbols in this file, in the menu.
    type_keys(&mut app, "<esc>");
    run(&mut app, "lsp-symbols", "");
    assert!(deliver_until(&mut app, |app| app.core.panels.menu().is_some()), "{}", message(&app));
    let symbols: Vec<String> = menu_items(&app).iter().map(|i| i.label.clone()).collect();
    assert!(symbols.contains(&"user_cache_dir".to_string()), "{symbols:?}");
    type_keys(&mut app, "<esc>");

    // Go to definition: from a call in another file, back to config.rs.
    run(&mut app, "open-file", "src/session/mod.rs:89:30");
    run(&mut app, "lsp-definition", "");
    let arrived = deliver_until(&mut app, |app| app.core.editor.editor().name() == "src/config.rs");
    assert!(arrived, "{}", message(&app));
    assert_eq!(app.core.editor.editor().cursor_position().0, 7, "on `pub fn user_config_dir`");

    // A type error, typed (not saved): marked in the gutter, its message
    // after the line.
    type_keys(&mut app, "e    let wrong: u32 = \"text\";<esc>");
    let marked = |app: &App| {
        let editor = app.core.editor.editor();
        let looks = editor.decorations().line_looks(editor.rope());
        looks.get(&8).and_then(|look| look.sign.as_ref()).is_some()
    };
    assert!(wait_long(&mut app, 120, marked), "no diagnostic: {}", message(&app));

    // Completion: the menu, filtered by what's typed; choosing inserts.
    type_keys(&mut app, "e    std::env::var_o");
    run(&mut app, "lsp-complete", "");
    assert!(deliver_until(&mut app, |app| app.core.panels.menu().is_some()), "{}", message(&app));
    let offered: Vec<String> = menu_items(&app).iter().map(|i| i.label.clone()).collect();
    assert!(offered.iter().any(|l| l.starts_with("var_os")), "{offered:?}");
    type_keys(&mut app, "<ret><esc>");
    let line = app.core.editor.editor().slice(0, app.core.editor.editor().len()).lines().nth(9).unwrap_or_default().to_string();
    assert!(line.contains("std::env::var_os"), "{line}");
}

// ----- New files -----

#[test]
fn new_file_creates_the_file_and_its_folders_and_opens_it() {
    let dir = test_dir("new-file");
    let path = format!("{dir}/deeper/still/notes.txt");
    let mut app = app("");
    run(&mut app, "new-file", &path);
    // Written at once, folders and all, as one empty line, and opened saved.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "\n");
    assert_eq!(app.core.editor.editor().name(), path);
    assert!(!modified(&app));

    // An existing file is opened, never replaced.
    type_keys(&mut app, "fhello<esc><c-s>");
    run(&mut app, "close-buffer", "");
    run(&mut app, "new-file", &path);
    assert_eq!(text(&app), "hello\n");
    assert!(message(&app).contains("already exists"), "{}", message(&app));

    // Nothing outside the working directory.
    run(&mut app, "new-file", "../outside.txt");
    assert!(message(&app).contains("outside the working directory"), "{}", message(&app));
    assert!(!std::path::Path::new("../outside.txt").exists());
}

#[test]
fn new_file_asks_for_the_path_starting_in_the_current_folder() {
    let dir = test_dir("new-file-asked");
    let first = format!("{dir}/first.txt");
    let mut app = app("");
    run(&mut app, "new-file", &first);

    // From the command menu it has no argument, so it asks in a box that
    // starts with the current file's folder.
    type_keys(&mut app, ":new-file<ret>");
    let (panel, value) = app
        .core
        .panels
        .iter()
        .find_map(|p| match &p.content {
            Content::Widgets(widgets) => widgets.iter().find_map(|w| match &w.kind {
                WidgetKind::Input(input) => Some((p.id, input.value.clone())),
                _ => None,
            }),
            _ => None,
        })
        .expect("a box for the path");
    assert_eq!(value, format!("{dir}/"));

    let second = format!("{dir}/second.txt");
    ui(&mut app, panel, UiAction::Submitted(second.clone()));
    assert!(std::path::Path::new(&second).exists());
    assert_eq!(app.core.editor.editor().name(), second);
    assert!(app.core.panels.iter().next().is_none(), "the box closes");
}

#[test]
fn git_add_refuses_what_it_cant_stage_as_shown() {
    let mut app = app("abc");
    run(&mut app, "git-add", "");
    assert_eq!(message(&app), "*scratch* isn't a file");
    // Unsaved edits wouldn't be in what git stages, so it says to write first.
    run(&mut app, "open-file", "Cargo.toml");
    type_keys(&mut app, "fx<esc>");
    run(&mut app, "git-add", "");
    assert!(message(&app).contains("unsaved changes"), "{}", message(&app));
}

// ----- Code lens -----

#[test]
fn code_lens_shrinks_all_but_the_outline_and_the_cursor_line() {
    let mut app = app("fn a() {\n    body\n}\n\nstruct B;\n");
    // Each line's scale, 1.0 where nothing shrinks it.
    let scales = |app: &App| {
        let editor = app.core.editor.editor();
        let looks = editor.decorations().line_looks(editor.rope());
        (0..editor.line_count()).map(|n| looks.get(&n).map_or(1.0, |look| look.scale)).collect::<Vec<f32>>()
    };
    // No grammar here, so the outline is the lines that aren't indented or
    // blank; the body and the blank line shrink. Space l, as Ctrl-e.
    type_keys(&mut app, "<space>l");
    assert_eq!(scales(&app), [1.0, 0.15, 1.0, 0.15, 1.0]);
    assert!(message(&app).starts_with("code lens"), "{}", message(&app));
    // The cursor's line is always full size.
    type_keys(&mut app, "j");
    assert_eq!(scales(&app), [1.0, 1.0, 1.0, 0.15, 1.0]);
    // Edits keep it in step: a new indented line shrinks too.
    type_keys(&mut app, "e    more<esc>");
    assert_eq!(scales(&app), [1.0, 0.15, 1.0, 1.0, 0.15, 1.0]);
    // Again to zoom back in.
    type_keys(&mut app, "<c-e>");
    assert!(scales(&app).iter().all(|&scale| scale == 1.0));
    assert_eq!(message(&app), "code lens off");
}

// ----- Ast mode -----

#[test]
fn ast_mode_selects_syntax_nodes_with_hjkl() {
    let mut app = app("let a = 1;\n{ let b = 2; let c = 3; }\n");
    app.syntax = Some(Syntax::new(crate::syntax::fixture_languages()).unwrap());
    app.core.editor.editor_mut().set_name("example.demo".into());
    app.update_syntax();
    app.core.editor.editor_mut().set_selection(Selection::point(4));
    let mode = |app: &App| app.core.editor.editor().mode().to_string();

    // v enters it, selecting the node under the cursor.
    type_keys(&mut app, "v");
    assert_eq!(mode(&app), "ast");
    assert_eq!(selected(&app), "a");
    // k out to the parent, l to the next sibling, j in to the first child.
    type_keys(&mut app, "k");
    assert_eq!(selected(&app), "let a = 1;");
    type_keys(&mut app, "l");
    assert_eq!(selected(&app), "{ let b = 2; let c = 3; }");
    type_keys(&mut app, "j");
    assert_eq!(selected(&app), "let b = 2;");
    type_keys(&mut app, "l");
    assert_eq!(selected(&app), "let c = 3;");
    type_keys(&mut app, "l");
    assert_eq!(selected(&app), "let c = 3;", "nothing after the last child: it stays");
    type_keys(&mut app, "h");
    assert_eq!(selected(&app), "let b = 2;");
    // Esc leaves, keeping the node selected for normal mode's keys.
    type_keys(&mut app, "<esc>");
    assert_eq!(mode(&app), "normal");
    assert_eq!(selected(&app), "let b = 2;");
    // Normal mode's own keys don't walk the tree.
    type_keys(&mut app, "l");
    assert_eq!(selected(&app), " ");

    // Without a grammar there's no tree, so it says so and stays in normal.
    let mut plain = self::app("abc");
    type_keys(&mut plain, "v");
    assert_eq!(plain.core.editor.editor().mode(), "normal");
    assert!(message(&plain).contains("no grammar"), "{}", message(&plain));
}

#[test]
fn ast_mode_has_every_tree_sitter_selection() {
    let text = "let a = 1;\n{ let b = 2; let c = 3; let e = 5; }\n# note\n{ let d = 4; }\n";
    let mut app = app(text);
    app.syntax = Some(Syntax::new(crate::syntax::fixture_languages()).unwrap());
    app.core.editor.editor_mut().set_name("example.demo".into());
    app.update_syntax();
    // Every dot's text, in order.
    let all = |app: &App| {
        let editor = app.core.editor.editor();
        editor.dots().iter().map(|d| editor.slice(d.start(), d.end() + 1)).collect::<Vec<_>>()
    };
    let at = |app: &mut App, index: usize| {
        app.core.editor.editor_mut().set_dots(&[Selection::point(index)]);
    };

    // On `b`, then out to its binding.
    at(&mut app, 17);
    type_keys(&mut app, "vk");
    assert_eq!(selected(&app), "let b = 2;");
    // L grows over the next node beside it, H over the one before.
    type_keys(&mut app, "L");
    assert_eq!(selected(&app), "let b = 2; let c = 3;");
    // ml and mh: the last and first of them, even from a grown selection.
    type_keys(&mut app, "ml");
    assert_eq!(selected(&app), "let e = 5;");
    type_keys(&mut app, "H");
    assert_eq!(all(&app), ["let c = 3; let e = 5;"]);
    type_keys(&mut app, "mh");
    assert_eq!(selected(&app), "let b = 2;");
    // K: a dot on every sibling.
    type_keys(&mut app, "K");
    assert_eq!(all(&app), ["let b = 2;", "let c = 3;", "let e = 5;"]);

    // mk: the top-level item, then J: a dot on each of its children.
    at(&mut app, 17);
    type_keys(&mut app, "mk");
    assert_eq!(selected(&app), "{ let b = 2; let c = 3; let e = 5; }");
    type_keys(&mut app, "J");
    assert_eq!(all(&app), ["let b = 2;", "let c = 3;", "let e = 5;"]);

    // Text objects, from textobjects.scm: i (inside) and o (all of it) then a letter.
    at(&mut app, 28);
    type_keys(&mut app, "ia");
    assert_eq!(selected(&app), "c");
    type_keys(&mut app, "oa");
    assert_eq!(selected(&app), "let c = 3;");
    type_keys(&mut app, "of");
    assert_eq!(selected(&app), "{ let b = 2; let c = 3; let e = 5; }");
    // ] and [ then a letter: the next and previous whole one.
    type_keys(&mut app, "]f");
    assert_eq!(selected(&app), "{ let d = 4; }");
    type_keys(&mut app, "[f");
    assert_eq!(selected(&app), "{ let b = 2; let c = 3; let e = 5; }");
    type_keys(&mut app, "]c");
    assert_eq!(selected(&app), "# note");
    type_keys(&mut app, "iT");
    assert!(message(&app).starts_with("no test.inside here"), "{}", message(&app));
    type_keys(&mut app, "iz");
    assert!(message(&app).starts_with("text objects: f function"), "{}", message(&app));
    assert_eq!(app.core.editor.editor().mode(), "ast", "all without leaving ast mode");
}
