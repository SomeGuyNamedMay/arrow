# Arrow

A modal text editor in the style of [Kakoune](https://kakoune.org), written in
Rust. The editor itself only stores text and draws it. **Everything it does
(modes, motions, editing, undo, key bindings, the file manager) comes from
plugins**, which are sandboxed WebAssembly components. A plugin you write
uses the same API as the built-in ones and can replace any of them.

Arrow is early work: it edits text, browses, opens and saves files, keeps
several buffers and highlights syntax.

## Building

You need:

- Rust (2024 edition) and the WebAssembly target the plugins are built for:
  ```sh
  rustup target add wasm32-wasip2
  ```
- `cmake` on your PATH. tree-sitter's WebAssembly support uses it while
  building. On Windows it comes with Visual Studio Build Tools, or install it
  with `winget install Kitware.CMake`.

Then:

```sh
cargo run      # build the bundled plugins and start the editor
cargo test     # unit tests, and end-to-end tests through the real plugins
```

The bundled plugins in `plugins/` are built automatically by `build.rs` and
embedded in the executable.

## Using it

Editing happens at **dots**: cursors that are also selections. You select
first, then act, and every command acts at every dot at once.

| Keys | What they do |
|---|---|
| `h` `j` `k` `l`, arrows | move (uppercase, or Shift+arrow, extends the dot instead) |
| `w` `e` `b` | select the next word, to the word's end, the previous word (`W` `E` `B` extend) |
| `x`, `%` | select the line, select everything |
| `gh` `gl` `gg` `ge` | go to line start, line end, buffer start, buffer end (`G…` extends) |
| `c`, `,` | add a dot on the line below the newest one, remove the oldest dot |
| `i` `a` `I` `A` `o` `O` | insert before, after, at line start, at line end, on a new line below or above |
| `Esc` | back to normal mode |
| `d` `s` `y` `p` `P` `R` | delete, change, yank, paste after, paste before, replace with yank |
| `r`, `~`, `` ` `` | replace characters, uppercase, lowercase |
| `>` `<` | indent, dedent |
| `u` `U` | undo, redo |
| `:` or `Alt-x` | command menu: type to filter, Enter to run |
| `?` | list every key binding and what it does |
| `Space f` | file manager (ranger style; `h` `j` `k` `l` to move, Enter to open) |
| `Space b` | switch between open buffers |
| `Ctrl-s` or `:write` | save the buffer to its file |
| `Space k` | close the current buffer (refused if it has unsaved changes; `:discard-buffer` closes it anyway) |
| `Space g` | list the files git reports as changed, and open one |
| `Space m` | preview the current Markdown file in a panel beside it (again to close) |
| `Ctrl-w` or click | move the keys to the next panel (or the one clicked), and back to the editor |
| `Ctrl-t` | open the terminal and type into it (in the terminal: back to the editor) |
| `Alt-t` | show or hide the terminal |
| `Alt-s`, `Space d`, `Space c` | sort lines, duplicate line, count words (from the text-tools plugin) |

Opening a file gives it a buffer of its own. Opening it again switches back to
that buffer, unsaved edits included. Each buffer has its own undo history,
and the yank register is shared, so you can copy between files.

A buffer with unsaved changes shows `[+]` after its name in the status bar,
and is marked "modified" in the buffer list. Undoing back to the saved text
clears the mark. Saving writes to a temporary file that then replaces the
original, so a failed save never leaves half a file. Only files inside the
folder Arrow was started in can be written.

### The terminal

`Ctrl-t` opens a terminal under the status bar, running your shell in the
folder Arrow was started in. It's a real terminal, so prompts, colors, line
editing and full-screen programs work. While it has the keys, everything goes
to the shell except two: `Ctrl-t` goes back to the editor with the terminal
still showing, and `Alt-t` hides it. `Shift-PageUp` and `Shift-PageDown`
scroll back through its history.

Hiding the terminal doesn't stop the shell: its output, directory and history
are all there when you bring it back. Its output is also saved, so when you
next start Arrow the terminal opens with the previous session's history above
a fresh shell. If the shell exits, any key starts a new one.

## Configuration

Arrow reads your setup from `%APPDATA%\arrow` on Windows, or
`$XDG_CONFIG_HOME/arrow` (usually `~/.config/arrow`) elsewhere:

```
arrow/
  config.wasm                       your config plugin: all of your settings
  plugins/*.wasm                    your other plugins, loaded at startup
  grammars/<grammar>.wasm           tree-sitter grammars
  queries/<language>/highlights.scm highlight queries
  state/terminal.log                the terminal's saved history (kept by Arrow)
```

Compiled plugins are cached separately, in `%LOCALAPPDATA%\arrow\cache` on
Windows or `~/.cache/arrow` elsewhere, so Arrow starts in a few milliseconds
after its first run. Deleting the cache is always safe; it's rebuilt as needed.

### The config plugin

There are no configuration files. Your settings are a WebAssembly plugin,
`config.wasm`, which Arrow loads after its bundled plugins and before your
others. It's an ordinary plugin (it can bind keys, add commands and react to
events) that may also use the `config` interface, which no other plugin can:

| function | what it sets |
|---|---|
| `use-theme(name)` | which theme Arrow draws with (see [Themes](#themes)) |
| `add-language(language)` | which grammar highlights which file extensions |
| `set-terminal(settings)` | the terminal's shell, its arguments and its height |
| `set-status-layout(left, right, hide)` | how the status bar is arranged |
| `allow-programs(plugin, programs)` | which programs one of your plugins may run |

The config plugin can call these functions at any time, not only at startup,
and Arrow applies the change straight away.

[`plugins/config-example`](plugins/config-example) uses every one of them.
Copy it, change what you like, and install it:

```sh
cargo build --release --target wasm32-wasip2 -p config-example
copy target\wasm32-wasip2\release\config_example.wasm %APPDATA%\arrow\config.wasm
```

### Themes

Every color Arrow draws comes from a theme, and themes come from plugins.
Any plugin can offer one with the `themes` interface; your config plugin
chooses which is used with `config.use-theme`. The bundled themes plugin
offers:

- [Rosé Pine](https://rosepinetheme.com): `rose-pine`, `rose-pine-moon` and
  `rose-pine-dawn` (light, and the default);
- [Catppuccin](https://catppuccin.com/palette): `catppuccin-latte`,
  `catppuccin-frappe`, `catppuccin-macchiato` and `catppuccin-mocha`.

A theme has a name, colors by slot (`editor.dot`, `status.normal`,
`terminal.ansi-1`, ...; `themes.color-slots()` lists them all), and colors
by tree-sitter capture (`keyword`; `function.method` falls back to
`function`). It can start from another theme, so changing a few colors
doesn't mean copying the rest:

```rust
themes::add_theme(&Theme {
    name: "my-dawn".to_string(),
    base: Some("rose-pine-dawn".to_string()),
    colors: vec![("editor.dot".to_string(), Rgb { r: 0x90, g: 0x7a, b: 0xa9 })],
    syntax: vec![("comment".to_string(), Rgb { r: 0x79, g: 0x75, b: 0x93 })],
})?;
config::use_theme("my-dawn")?;
```

A theme plugin of your own goes in `plugins/` like any other; the config
plugin can choose its theme by name even though it loads first.
[`plugins/themes`](plugins/themes) is the one to copy. Anything a theme
leaves out keeps Arrow's own default (Rosé Pine Dawn), and a theme nobody
offers is reported in the status bar at startup.

### Syntax highlighting

Highlighting uses [tree-sitter](https://tree-sitter.github.io) grammars
compiled to WebAssembly, so a grammar runs sandboxed and the same file works
on every platform. Build one from a grammar repository with the tree-sitter
CLI, and copy the repository's `queries/highlights.scm` alongside it:

```sh
tree-sitter build --wasm -o rust.wasm
```

Then add the language in your config plugin:

```rust
config::add_language(&Language {
    name: "rust".to_string(),
    extensions: vec!["rs".to_string()],
    grammar: None,     // default: grammars/<name>.wasm
    highlights: None,  // default: queries/<name>/highlights.scm
})?;
```

The colors come from the theme in use (see [Themes](#themes)).

The language follows the buffer's file extension, and the tree is updated
incrementally as you edit.

## Writing plugins

A plugin is a WebAssembly component for the `plugin` world in
[`wit/arrow.wit`](wit/arrow.wit). It can:

- read and change the text and the dots, open, switch and close buffers, and
  see which have unsaved changes;
- run any command, including the editor's own `write` (plugins can't write
  files themselves);
- define modes, register commands and bind keys (in Kakoune notation:
  `"gh"`, `"<a-s>"`, `"<space>d"`);
- subscribe to events: startup, buffer and selection changes, mode changes,
  and commands run;
- open menus and tree menus for the user to pick from (shown, like everything
  else, in a panel: they can be focused, clicked and closed the same way);
- run programs and talk to them through their standard input and output, if
  the user allows it (see below);
- show UI of their own in panels beside or below the editor (see below);
- add segments to the status bar (see below).

The easiest way to write one is Rust with
[`wit-bindgen`](https://github.com/bytecodealliance/wit-bindgen), as the
bundled plugins do. [`plugins/text-tools`](plugins/text-tools) is a small
example. Build it for `wasm32-wasip2` and put the `.wasm` in your `plugins/`
folder. Any language that can produce a component works too.

Plugins are sandboxed: each has its own memory, and can reach nothing outside
it but stdout and stderr (the bundled file manager also gets read-only access
to the folder Arrow was started in). A plugin call that runs for more than
about half a second is stopped, and a plugin that crashes or times out is
disabled without taking the editor down.

### Panels

The `panels` interface lets a plugin open a panel on the left, right or bottom
of the window, showing either widgets or a buffer's text. The widgets are:

- styled text, with roles such as heading, code or link, and sizes;
- columns, which can be framed as code, a quote or a card;
- rows, buttons, one-line text inputs, dividers and spacers.

Arrow draws the panel in its own colors, and plugins don't draw anything
themselves. Because WIT can't describe a tree directly, a panel's widgets are
a flat list in which each names its parent column or row. What the user does
comes back as `ui` events, sent only to the plugin that owns the panel:
clicking a button or a link, typing, pressing Enter, or closing the panel.

Clicking a panel, or `Ctrl-w`, gives it the keys: it's outlined and its
header lists what they do. Clicking the editor, or `Esc`, takes them back. A
panel can name a mode whose bindings then
apply. Keys it leaves unbound are Arrow's: `j` `k`, the arrows, `PageUp`
`PageDown` and `g` `G` scroll; `q` closes the panel; and `Esc` goes back to the
editor. `create-buffer` and `set-buffer-text` let a plugin fill a buffer of its
own, such as a log or a proof assistant's goals, and show it in a panel without
it becoming the current buffer.

[`plugins/markdown`](plugins/markdown) is the example: `Space m` shows the
current Markdown buffer rendered, keeps it up to date as you type and switch
buffers, and opens linked files when you click their links.

### The status bar

Arrow draws the status bar itself, in the style of Powerline: colored blocks
joined by arrows, with the mode, git branch and file on the left and the
selections and cursor position on the right. It keeps the parts that change with every
key: the message, the file name with `[+]` for unsaved changes, the cursor's
position, the selections and the mode. Plugins add segments of their own with
the `status` interface, for things that change now and then: the bundled git
plugin shows the current branch, and clicking it lists the changed files.
Each segment has:

- styled text;
- a side (left or right);
- a priority: higher priority sits nearer the edge, and stays longest when
  the window is too narrow for every segment;
- optionally, a buffer, so it only shows while that buffer is current;
- optionally, a command to run when it's clicked.

Your config plugin can rearrange the bar with `set-status-layout`, naming
segments by id. The host's are `message`, `file`, `position`, `selections`
and `mode`; plugins' are `<plugin>.<id>`, such as `git.branch`.

```rust
config::set_status_layout(
    &["mode".into()],                           // from the left edge
    &["git.branch".into(), "position".into()],  // ending at the right edge
    &["selections".into()],                     // hidden
)?;
```

Listed segments go where you put them, and are the last to be dropped when
space is short. The rest keep their plugin's side and priority.

### Running programs

The `process` interface lets a plugin start a program, such as a proof
assistant, a REPL or a compiler, write to its standard input, and receive its
output. `spawn` returns an id straight away. The output then arrives as
`process-output` events, followed by one `process-exited`, sent only to the
plugin that started the program. Writing never blocks the editor.

Because running a program reaches outside the sandbox, a plugin may only start
the programs your config plugin allows:

```rust
// The plugin's file name without .wasm, then the programs it may start
// (["*"] allows any).
config::allow_programs("proof", &["coqtop".to_string()])?;
```

A bare name like `coqtop` allows that program as found on your PATH, and only
when the plugin asks for it by bare name. A path allows exactly that file. A
plugin that is disabled after a crash has its programs stopped.

[`plugins/git`](plugins/git) is a small example: `Space g` runs `git status`
and lists the changed files in a menu to open.

## How it's built

Plugins run asynchronously, off the UI thread, so a slow one never freezes the
window, and keys you press meanwhile are handled in order. Text is stored in a
[rope](https://docs.rs/ropey), so edits stay fast in large files. See
[`CLAUDE.md`](CLAUDE.md) for a map of the source and the design rules.

## License

GPL-3.0. See [`LICENSE`](LICENSE).
