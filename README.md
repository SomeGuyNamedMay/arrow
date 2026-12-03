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

After a key that starts a longer sequence, like `Space` or `g`, a box at the
bottom right (with a line-art cat in its corner, after Kakoune's) lists the keys
that can follow and what they do; `+…` entries lead to more keys. It goes
with the next key, and Esc cancels the sequence.

The keyboard is split by job (QWERTY, down the middle): **everything that
selects is on the right hand, and everything that changes mode is on the
left.** Editing keys sit where they fit.

| Keys | What they do |
|---|---|
| **Right hand: selecting** | |
| `h` `j` `k` `l`, arrows | move (uppercase, or Shift+arrow, extends the dot instead) |
| `u` `i` `o` | select the previous word, to the word's end, the next word (`U` `I` `O` extend; with Alt, WORDs) |
| `'`, `"` | select the line, select everything |
| `mh` `ml` `mi` `mk` `mj` `mn` | go to line start, line end, first non-blank, buffer start, last line, buffer end (`M…` extends) |
| `.`, `,` | add a dot on the line below the newest one, remove the oldest dot |
| `;`, `Alt-;` | collapse each dot to its cursor, flip which end is the cursor |
| **Left hand: changing mode** | |
| `f` `a` `F` `A` | insert before, after, at line start, at line end |
| `e` `E` | insert on a new line below, above |
| `s` | change: delete the selection and insert |
| `v` | ast mode: select syntax tree nodes (see [Ast mode](#ast-mode)) |
| `Esc` | back to normal mode |
| **Editing** | |
| `d` `y` `p` `P` `R` | delete, yank, paste after, paste before, replace with yank |
| `r`, `~`, `` ` `` | replace characters, uppercase, lowercase |
| `>` `<` | indent, dedent |
| `z` `Z` | undo, redo |
| `:` or `Alt-x` | command menu: type to filter, Enter to run |
| `?` | list every key binding and what it does |
| `Space f` | file manager (ranger style; `h` `j` `k` `l` to move, Enter to open) |
| `Space b` | switch between open buffers |
| `Ctrl-s` or `:write` | save the buffer to its file (folders it needs are made) |
| `:new-file` | create a file: asks for its path (starting in the current file's folder), writes it, and opens it; an existing file is just opened |
| `Space k` | close the current buffer (refused if it has unsaved changes; `:discard-buffer` closes it anyway) |
| `:git-…` | git (see [Git](#git)): `:git-status`, `:git-commit`, `:git-next-hunk`… |
| `:lsp-…` | language server (see [Language servers](#language-servers)): `:lsp-definition`, `:lsp-references`, `:lsp-hover`… |
| `Ctrl-n` (insert mode) | complete the word before the cursor |
| `:reload`, `:reload-all` | read the file again from disk (`reload !` throws away unsaved changes) |
| `:markdown-preview` | preview the current Markdown file in a panel beside it (again to close) |
| `:markdown-inline` | turn the inline Markdown preview off or on (see below) |
| `Space i` | open the Claude Code panel and type a message (see below) |
| `Space I` | show or hide the Claude panel |
| `Space y`, `Space n` | accept or reject what Claude is waiting on: an edit, or running a tool |
| `Space Y` | accept everything Claude is waiting on |
| `Space o` | go to the edit Claude proposes |
| `Ctrl-w` or click | move the keys to the next panel (or the one clicked), and back to the editor |
| `Ctrl-t` or `Space t` | open the terminal and type into it (in the terminal, `Ctrl-t` goes back to the editor) |
| `Alt-t` | show or hide the terminal |
| `Alt-s`, `:duplicate-line`, `:count-words` | sort lines, duplicate line, count words (from the text-tools plugin) |
| `Space l`, `Ctrl-e` or `:code-lens` | code lens: zoom out to the file's outline, the rest shrunk to slivers; again to zoom back in (see [Code lens](#code-lens)) |

`Space` holds only the file manager, buffers, the terminal, Claude and the code lens. Every
other plugin command is in the command menu (`:`), and the config plugin can
bind any of them to keys.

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

The `terminal` command given a command line (`run-command("terminal",
Some("cargo test"))` from a plugin) shows the terminal and runs that line in
the shell, leaving the keys with the editor. Code lenses' `▶ Run` uses this.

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

### Git

Git's commands are in the command menu (`:`); they aren't bound to keys:

| command | |
|---|---|
| `git-status` | the status panel (below) |
| `git-commit` | commit: a box for the message, with what's staged |
| `git-add` | stage the current file whole, including a new file git doesn't track yet (save it first) |
| `git-diff` | the current file's changes since the last commit, as a diff buffer |
| `git-diff-open` | on a line of a diff, go to the code it's about |
| `git-next-hunk` / `git-previous-hunk` | next / previous change in this file |
| `git-stage-hunk` / `git-reset-hunk` / `git-preview-hunk` | stage / reset / preview the change under the cursor |
| `git-log` / `git-file-history` | the log / this file's history (Enter shows a commit) |
| `git-branches` | switch branch, or create one |
| `git-stashes` | stashes: apply, pop, drop, or stash the changes |
| `git-push` / `git-pull` / `git-fetch` | push / pull (fast-forward only) / fetch |
| `git-blame-line` | show who last changed the cursor's line, after it (again to stop) |
| `git-blame` | the whole file's blame, by commit |
| `git-keep-ours` / `git-keep-theirs` / `git-keep-both` | in a merge conflict: keep ours / theirs / both |

**The status panel** lists the branch (with how far ahead of and behind its
upstream it is) and the files that are conflicted, staged, changed and
untracked. `j`/`k` move, and the keys it lists at the top act on the
highlighted file: `s` stage, `u` unstage, `x` discard (twice, since it can't
be undone), Enter open, `=` show its diff inline, `c` commit, `S`/`U` stage
or unstage everything, `P` push, `F` pull, `f` fetch, `b` branches, `l` log,
`z` stash, `Z` stashes, `r` refresh.

**Changes are marked in the gutter** as you type: `+` added, `~` changed, `_`
removed below. They compare the buffer, unsaved changes included, with
what's staged, so staging a change (`:git-stage-hunk`) clears its mark.

**Committing:** `Ctrl-Enter` in the message box commits. If nothing is
staged, it offers to stage everything instead: `Ctrl-Enter` again runs
`git add -A` (new files included) and commits it all. `a` switches to
amending the last commit (its message comes into the box); `d` asks Claude
Code to draft a message from the staged diff, if it's installed.

**Staying in step:** the status bar's branch segment shows `↑`/`↓` counts, and
Arrow looks at the repository every few seconds, so commits made in the
terminal show up. After a checkout, pull, stash or discard, open buffers are
reloaded from disk, unless they have unsaved changes. Git never waits for a
password (it fails with a message instead); on Windows, Git Credential
Manager asks in its own window.

### Language servers

Arrow talks to [language servers](https://microsoft.github.io/language-server-protocol/)
for errors as you type, going to definitions, completion and the like.
rust-analyzer is set up by default (`rustup component add rust-analyzer`
installs it); a server starts when you open a file it's for.

| command (from `:`) or key | |
|---|---|
| `lsp-definition` / `lsp-references` | go to the definition / list the references |
| `lsp-hover` | the documentation of what's under the cursor, in a panel |
| `lsp-code-actions` | code actions: fixes and refactors for the cursor's line |
| `lsp-rename` | rename, across the project (files are edited, not saved) |
| `lsp-format` | format the file |
| `lsp-symbols` / `lsp-workspace-symbols` | go to a symbol in this file / in the project |
| `lsp-diagnostics` | every diagnostic, in a list (Enter goes there) |
| `lsp-next-diagnostic` / `lsp-previous-diagnostic` | next / previous diagnostic in this file |
| `lsp-inlay-hints` | inlay hints (types, parameter names) on or off |
| `lsp-code-lens` | run the cursor line's code lens (`▶ Run`, `▶ Run Test`, `3 implementations`), or pick one of the file's |
| `lsp-code-lens-toggle` | code lenses shown or not |
| `lsp-restart` | restart the servers |
| `Ctrl-n`, in insert mode | complete the word before the cursor |

Errors and warnings are underlined, marked `●` in the gutter, with the
message after the line; the status bar counts them (`E1 W3`) or shows what
the server is doing ("indexing 40%"). Completion opens the menu, filtered by
what you've typed: keep typing to narrow it, Enter inserts. While you type a
call's arguments, the status bar shows its signature with the current
parameter in bold. Inlay hints show after the line.

Code lenses work as in Lapce. Lines with one are marked `▸` in the gutter,
with the lenses' titles after the line. `lsp-code-lens` runs the cursor line's
lens, or opens a menu when the line has several or none. rust-analyzer's
`▶ Run` and `▶ Run Test` type their `cargo` command into the terminal.
"N implementations" and "N references" list the places. Other commands are
sent back to the server. On a line with a diagnostic, the diagnostic's sign
and message win, and inlay hints leave lens lines alone.

To change a server's settings or add servers, have your config plugin run
`lsp-configure` with JSON (merged into what's there; `null` removes a
server), and allow the programs:

```rust
config::allow_programs("lsp", &["haskell-language-server-wrapper".to_string()])?;
ed::run_command("lsp-configure", Some(r#"{
  "rust": {"command": "rust-analyzer", "extensions": ["rs"],
           "settings": {"rust-analyzer": {"check": {"command": "clippy"}}}},
  "haskell": {"command": "haskell-language-server-wrapper", "args": ["--lsp"], "extensions": ["hs"]},
  "auto_complete": true
}"#));
```

A server has a `command`, its `args`, the file `extensions` it's for, a
`language_id` (default: its name), `settings` (what it's told when it asks
for configuration) and `initialization_options`. `"auto_complete": true` opens
completion by itself after `.` or `::`, `"inlay_hints": false` starts with
inlay hints off, and `"code_lens": false` starts with code lenses off.

### Concealing symbols

Like Vim's `conceal`, the bundled conceal plugin draws text as something
else, such as `->` as `→`, `\` as `λ` or `forall` as `∀`, while the file
keeps the real text. It works for any language with a grammar: add a query
next to its highlights, `queries/<language>/conceal.scm`, where each pattern
says what to draw with `#set!`:

```scheme
; queries/haskell/conceal.scm
((operator) @op (#eq? @op "->") (#set! conceal "→"))
((operator) @op (#eq? @op "=>") (#set! conceal "⇒"))
((operator) @op (#eq? @op "<-") (#set! conceal "←"))
("forall" @kw (#set! conceal "∀"))
```

Because it's a tree-sitter query, an `->` inside a string or a comment is
left alone. (The node names, here `operator`, are the grammar's: see its
`highlights.scm` for the ones to use.) A symbol shows as it really is while a
dot touches it, so you can edit it. Per pattern, `(#set! reveal "line")`
shows it whenever the cursor is on its line, and `"never"` never does. The
replacement is padded with spaces to the width of what it replaces, so the
columns after it don't move; `(#set! pad "false")` turns that off.
`:conceal-toggle` turns concealing off and on.

### Ast mode

Everything that selects by the syntax tree happens in a mode of its own.
`v` enters it, selecting the node under each dot (an identifier, say); then
`h` `j` `k` `l` move through the tree as it's drawn:

| key | |
|---|---|
| `k` (`↑`) | out to the node around it: `x` → `let x = 1;` → the block it's in |
| `j` (`↓`) | in to its first child |
| `l` (`→`), `h` (`←`) | the next / previous node beside it |
| `L`, `H` | grow the selection over the next / previous node beside it |
| `mh`, `ml` | the first / last node beside it |
| `mk` | the top-level item it's in (the function or type, say) |
| `J` | a dot on every node inside it |
| `K` | a dot on every node beside it (itself included) |
| `i` + letter, `o` + letter | inside / all of ("outside") a text object around it |
| `]` + letter, `[` + letter | the next / previous text object |
| `d`, `y`, `s`, `p`, `R`, `z`, `Z` | as in normal mode, staying in ast mode |
| `Esc` or `v` | back to normal mode, the nodes still selected |

It works at every dot at once. Only named nodes are selected, so `k` from an
argument goes to the argument list, not to a comma. It needs a grammar for
the buffer's language (see [Syntax highlighting](#syntax-highlighting));
without one, `v` says so and stays in normal mode.

**Text objects** come from `queries/<language>/textobjects.scm`, with
captures named as in nvim-treesitter and Helix. The letters are `f`
(`@function`), `t` (`@class`, for types), `a` (`@parameter`, for arguments),
`c` (`@comment`) and `T` (`@test`), each `.inside` or `.around`. For Rust:

```scheme
(function_item body: (_) @function.inside) @function.around
(struct_item) @class.around
(enum_item) @class.around
(impl_item body: (_) @class.inside) @class.around
(parameter) @parameter.around
(arguments (_) @parameter.around)
(line_comment) @comment.around
(block_comment) @comment.around
```

### Code lens

As in Lapce, `Space l` (or `Ctrl-e`, `:code-lens`) zooms out: the file's outline (its
functions, types, impls…) stays at full size and every other line shrinks to
a sliver, so the whole file's shape fits on the screen and you can see where
the bulk of the code is. The cursor's line stays full size; move as usual,
then `Space l` again to zoom back in where the cursor is. It's per buffer.

What counts as the outline comes from `queries/<language>/lens.scm`, if the
language has one: the first line of everything it captures. For Rust:

```scheme
(source_file (_) @item)
(declaration_list (_) @item)
```

keeps top-level items and what's inside `impl` and `trait` blocks. Without a
query (or a grammar), the outline is the lines that aren't indented or blank.

### Inline Markdown preview

`.md` files are drawn styled in place, like Obsidian's live preview:
headings bigger, `*emphasis*` in italics, `` `code` `` on a shaded
background, links underlined, bullets as `•`, code blocks shaded and quotes
behind a bar. The markup (`#`, `**`, backticks, `](url)`) is hidden except on
the line the cursor is on, where it shows so you can edit it. `:markdown-inline` turns
it off and on. (For a rendered preview in a panel, `:markdown-preview`.)

### Claude Code

`Space i` opens a panel beside the editor with a prompt box at the top
(Enter starts a new line, `Ctrl-Enter` sends) and the conversation under it,
newest first. Claude Code runs in the background, and it works with the
editor rather than around it:

- it can see what you have selected and the files you have open, unsaved
  changes included (Arrow tells it which file you're in with each message);
- it changes files only through the editor: each edit is made in the
  buffer. Claude Code's own file-writing tools are turned off;
- it runs in one of two modes, switched with `t` in the panel
  (`:claude-mode`):
  - **auto mode**, the default: edits are made and saved straight away,
    and Claude Code runs in its own auto permission mode
    (`--permission-mode auto`), deciding which tool uses are safe. Anything
    it still wants checked (a risky shell command, say) waits in the panel
    for you to allow or deny. `u` in a file undoes Claude's edit there;
  - **asking first**: each edit is highlighted and the panel shows the
    diff. Accept it (`Space y`) and the file is saved; reject it (`Space n`)
    and it's undone; `Space o` takes you to it. Every shell command and
    other tool that needs permission waits for you to allow or deny it.

  Switching restarts Claude Code in the new mode with your next message
  (after the reply it's working on), carrying on the same conversation.
  Auto mode needs a version of Claude Code with that permission mode.

It's all on the keyboard. In the prompt box, `Esc` leaves the box, and the
panel then has the keys (it lists them as you go):

| key | |
|---|---|
| `f`, `a`, `Enter` | back to the prompt box |
| `y`, `n` | accept / reject (or allow / deny) what's waiting |
| `Y` | accept everything waiting |
| `o` | go to the proposed edit, in the editor |
| `t` | switch between auto mode and asking first |
| `c`, `Ctrl-c` | stop Claude's reply (the next message carries on the conversation) |
| `r` | send your last message again |
| `N` | start a new conversation |
| `j` `k`, `q`, `Esc` | scroll, close the panel, back to the editor |

The status bar shows what Claude is doing (`claude: working…`, `claude:
waiting for you`, the number of edits made), with `(auto)` in auto mode.

It needs [Claude Code](https://docs.anthropic.com/en/docs/claude-code)
installed, as `claude` on your PATH. If it's somewhere else, point the plugin
at it from your config plugin, and allow it to run that path:

```rust
config::allow_programs("claude", &[path.to_string()])?;
ed::run_command("claude-program", Some(path));
```

How it works: the plugin is an MCP server for Claude Code, with tools
(`get_selection`, `get_open_buffers`, `get_buffer`, `propose_edit` and
`approve`) answered from the editor. A sandboxed plugin can't open the socket
MCP needs, so Arrow carries the messages: the plugin runs `arrow mcp-bridge
serve`, which listens on a local port and writes an MCP config that has
Claude Code run `arrow mcp-bridge connect`; the two halves then pass the
messages between Claude Code and the plugin. Only a program that knows a
random token from that config can connect.

## Writing plugins

A plugin is a WebAssembly component for the `plugin` world in
[`wit/world.wit`](wit/world.wit), whose interfaces each have a file
in [`wit/`](wit). It can:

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
- add segments to the status bar (see below);
- set timers (`set-timer`), which come back as `timer` events: to look again
  later, or to wait for a pause in typing;
- change how parts of a buffer are drawn, with decorations (see below);
- query the syntax tree the editor keeps for each buffer (see below).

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
- rows, buttons, dividers and spacers;
- one-line text inputs, and text areas of several lines (Enter starts a new
  line, `Ctrl-Enter` sends the text and empties the box). `focus-input` puts
  the cursor in either, ready to type.

A panel can also show a **list driven by keys** (`list-view`), which Arrow
runs like a menu: rows that are items, section headers and lines of text;
`j`/`k` (and the arrows, `g`/`G`, PageUp/PageDown) move over the items; and
keys the plugin names (`s`, `<ret>`…) run its commands with the highlighted
row's value. New content keeps the highlight on the same row, so a plugin
can redraw after every change. The git status panel is one.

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

[`plugins/markdown`](plugins/markdown) is the example: `:markdown-preview` shows the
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
plugin that is disabled after a crash has its programs stopped. The name
`arrow` means Arrow's own executable, for its helpers (`arrow mcp-bridge`).

[`plugins/git`](plugins/git) is the big example: every git operation is a
program run, whose output comes back as events (see its `jobs` module).

### Decorations

The `decorations` interface changes how a buffer is drawn without changing
its text. A decoration covers a range of characters and can:

- color it from the theme (`role`), and make it bold, italic, underlined,
  struck through, or put it on the code background;
- conceal it: draw other text instead (`"→"`), or nothing (`""`), optionally
  padded to the width of what it replaces;
- say when concealed text shows as it really is: never, while a dot is on
  its line, or while a dot touches it.

Line styles make a whole line bigger (`scale`, a percentage) or shade it,
put a sign in the gutter before its number (git's `+` and `~`), or show
text after its end that isn't part of the buffer (git blame).
Each plugin's decorations live in named layers per buffer, and setting a
layer replaces it. When the text changes, the editor moves decorations along
with it and drops the ones the change touched, so the plugin can recompute
them from the `buffer-changed` event that follows.

[`plugins/markdown`](plugins/markdown/src/inline.rs) (the inline preview) and
[`plugins/conceal`](plugins/conceal) are the examples.

### The syntax tree

The `syntax` interface runs tree-sitter queries over the tree the editor
already keeps for highlighting, and returns what they captured, with each
pattern's `#set!` properties. A query is written out, or named after a file
in `queries/<language>/` (`file("conceal")`). Compiled queries are kept, so
asking on every change is cheap. The tree is brought up to date before every
event, so ask from an event handler; straight after an edit of your own the
tree is behind, and `captures` says so.

`node-covering` and `node-children` walk the tree a step at a time: the
smallest named node covering a range (or the smallest bigger one, to grow a
selection), and a node's named children. Ast mode is built on them.

## How it's built

Plugins run asynchronously, off the UI thread, so a slow one never freezes the
window, and keys you press meanwhile are handled in order. Text is stored in a
[rope](https://docs.rs/ropey), so edits stay fast in large files. See
[`CLAUDE.md`](CLAUDE.md) for a map of the source and the design rules.

## License

GPL-3.0. See [`LICENSE`](LICENSE).
