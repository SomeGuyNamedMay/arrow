//! Grammar loading, incremental parsing and highlighting, against the tiny demo
//! grammar in `tests/fixtures`.



use iced::Color;

use super::config::DEFAULT_THEME;
use super::*;

fn syntax() -> Syntax {
    Syntax::new(fixture_languages()).unwrap()
}

fn demo_buffer(text: &str) -> TextEditor {
    let mut editor = TextEditor::new(text);
    editor.editor_mut().set_name("example.demo".into());
    editor
}

fn sexp(syntax: &Syntax) -> String {
    syntax.tree(0).unwrap().root_node().to_sexp()
}

fn hex(color: Option<Color>) -> String {
    color.map_or("-".into(), |c| {
        let [r, g, b, _] = c.into_rgba8();
        format!("#{r:02x}{g:02x}{b:02x}")
    })
}

#[test]
fn the_buffer_name_picks_the_language() {
    let mut syntax = syntax();
    let mut editor = demo_buffer("let x = 1;\n");
    syntax.update(0, &mut editor).unwrap();
    assert_eq!(
        sexp(&syntax),
        "(source_file (binding name: (identifier) (number)))"
    );
    assert!(editor.highlighter().is_some());

    // A name with no configured language turns highlighting off.
    editor.editor_mut().set_name("notes.txt".into());
    syntax.update(0, &mut editor).unwrap();
    assert!(syntax.tree(0).is_none());
    assert!(editor.highlighter().is_none());
}

#[test]
fn incremental_parses_match_a_fresh_parse() {
    let mut syntax = syntax();
    let mut editor = demo_buffer("let a = 1;\n{ let b = \"two\"; }\n");
    syntax.update(0, &mut editor).unwrap();
    // Edits on several lines, multi-line inserts and non-ASCII text, all
    // applied in one batch the way a multi-dot command does.
    let text = editor.editor_mut();
    text.replace(4, 5, "first");
    text.replace(0, 0, "# héllo\nlet z = 9;\n");
    let end = text.len();
    text.replace(end, end, "{\n  { let c = d; }\n}\n");
    syntax.update(0, &mut editor).unwrap();

    let mut fresh = self::syntax();
    let mut copy = demo_buffer(&editor.editor().slice(0, editor.editor().len()));
    fresh.update(0, &mut copy).unwrap();
    assert_eq!(sexp(&syntax), sexp(&fresh));
    assert!(!sexp(&syntax).contains("ERROR"), "{}", sexp(&syntax));
}

#[test]
fn highlights_use_the_theme_innermost_and_first_pattern_first() {
    let mut syntax = syntax();
    let mut editor = demo_buffer("let x = y; # é\n");
    syntax.update(0, &mut editor).unwrap();
    let rope = editor.editor().rope();
    let colors = editor.highlighter().unwrap().colors(rope, 0..rope.len_chars());
    let at = |i: usize| hex(colors[i]);
    assert_eq!(at(0), "#ff0000", "`let` is a keyword (theme)");
    assert_eq!(at(3), "-", "spaces aren't captured");
    // `x` is captured as @variable first, so later patterns don't recolor it.
    assert_eq!(at(4), "#0000ff");
    assert_eq!(at(8), "#00ff00", "`y` falls through to @variable.other");
    let comment = hex(DEFAULT_THEME.iter().find(|(n, _)| *n == "comment").map(|(_, c)| *c));
    assert_eq!(at(11), comment, "comments use the default theme");
    assert_eq!(at(13), comment, "and color every character, not every byte");

    // Only the requested characters are colored.
    let visible = editor.highlighter().unwrap().colors(rope, 4..9);
    assert_eq!(visible.len(), 5);
    assert_eq!(hex(visible[0]), "#0000ff");
}

#[test]
fn missing_grammars_and_bad_config_are_reported() {
    let mut syntax = syntax();
    let mut editor = TextEditor::new("anything\n");
    editor.editor_mut().set_name("file.missing".into());
    let error = syntax.update(0, &mut editor).unwrap_err();
    assert!(error.contains("missing.wasm"), "{error}");
    // Reported once, not on every key.
    assert!(syntax.update(0, &mut editor).is_ok());

}

#[test]
fn plugins_queries_capture_with_their_properties() {
    let mut syntax = syntax();
    let mut editor = demo_buffer("let x = 1;\nlet arrow = 2;\n");
    syntax.update(0, &mut editor).unwrap();
    let tree = editor.syntax_tree().unwrap();
    assert_eq!(tree.language, "demo");
    assert_eq!(tree.revision, editor.editor().revision());
    let rope = editor.editor().rope();
    let mut cache = QueryCache::default();

    // From the language's `conceal.scm`.
    let found = cache.captures(tree, rope, QuerySource::File("conceal"), 0..rope.len_chars()).unwrap();
    let arrow = found.iter().find(|c| c.name == "arrow").unwrap();
    assert_eq!((arrow.start, arrow.end), (15, 20));
    assert_eq!(arrow.properties, [("conceal".to_string(), Some("→".to_string()))]);
    assert_eq!(found.iter().filter(|c| c.name == "let").count(), 2);
    // Only between the characters asked for.
    let found = cache.captures(tree, rope, QuerySource::File("conceal"), 11..rope.len_chars()).unwrap();
    assert_eq!(found.iter().filter(|c| c.name == "let").count(), 1);

    // Written out; a missing file; a bad query; a path instead of a name.
    let found = cache.captures(tree, rope, QuerySource::Text("(number) @n"), 0..rope.len_chars()).unwrap();
    assert_eq!(found.len(), 2);
    assert!(cache.captures(tree, rope, QuerySource::File("missing"), 0..1).unwrap().is_empty());
    let error = cache.captures(tree, rope, QuerySource::Text("(nonsense) @n"), 0..1).unwrap_err();
    assert!(error.contains("line 1"), "{error}");
    assert!(cache.captures(tree, rope, QuerySource::File("../highlights"), 0..1).is_err());
}
