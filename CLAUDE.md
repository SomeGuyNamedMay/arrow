# Arrow

A Kakoune-style modal text editor in Rust (iced GUI). The host stores text and
draws it; **all editing behaviour comes from WebAssembly component plugins**
(wasmtime), including the built-in modes, motions, undo and key bindings.

`README.md` is the user-facing guide. It covers the key bindings, the config
folder (`config.wasm`, grammars, queries), the config plugin and what plugins
can do. Update it when you change a default binding, the `config` interface
or the plugin API.

## Build and test

- `cargo test` runs everything that matters: unit tests plus end-to-end
  session tests that load the real bundled plugins and type keys.
- `cargo build` / `cargo run` start the editor.
- Requirements:
  - the `wasm32-wasip2` target (`rustup target add wasm32-wasip2`), because
    `build.rs` builds the plugins in `plugins/` with it.
  - `cmake` on PATH: tree-sitter's `wasm` feature (via `wasmtime-c-api`) runs
    it to generate headers. On this machine it may only exist inside Visual
    Studio Build Tools (`...\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin`).
- `build.rs` rebuilds plugins automatically when `wit/` or `plugins/*/src`
  change, into `target/plugins`, and the host embeds them with `include_bytes!`.
- `LNK4217` linker warnings on Windows come from tree-sitter's C code and are
  harmless.
- The code isn't rustfmt-formatted. Don't run `cargo fmt` over the whole
  workspace as part of an unrelated change.

## Layout

```
wit/                     the plugin API (the contract between host and plugins):
                         one file per interface; world.wit has the package
                         line (its version) and the `plugin` world
build.rs                 builds plugins/* to wasm and copies them to OUT_DIR
src/
  main.rs                module overview, main()
  app.rs                 iced window: key inbox, Frame snapshot, async dispatch
  session/mod.rs         Session: key → command → events → follow-ups → syntax
  session/write.rs       saving a buffer to its file (the `write` app command)
  terminal/              scratchpad terminal: mod.rs (pty, shell, screen,
                         transcript), panel.rs (show/hide/focus, owned by App),
                         keys.rs (keys → xterm bytes), view.rs, config.rs
  session/tests.rs       end-to-end tests through the bundled plugins
  config.rs              user config dir (%APPDATA%\arrow, ~/.config/arrow)
  mcp_bridge.rs          `arrow mcp-bridge serve|connect`: lets a plugin be
                         an MCP server (relays lines over a localhost socket)
  theme.rs               every color the host draws, as named slots
  components/text_editor/decorations.rs  plugins' decorations, kept on each
                         buffer's Editor and shifted on every edit
  syntax/query.rs        plugins' tree-sitter queries (`syntax` interface),
                         SyntaxTree, QueryCache
  plugins/themes.rs      themes plugins offer, the chosen one, resolving
  plugins/settings.rs    what the config plugin set (languages, terminal,
                         permissions), on `Core::settings`
  plugins/mod.rs         loading/calling plugins, Core (state lent to plugins)
  plugins/host_api.rs    host implementations of the WIT interfaces
  plugins/registry.rs    modes, commands, key bindings, subscriptions
  plugins/buffers.rs     multiple buffers on Core (open/switch/close/list)
  plugins/snapshots.rs   undo snapshots on Core (rope clones, by id)
  plugins/status.rs      plugins' status bar segments, their layout
  plugins/compile_cache.rs  compiled plugins saved between runs
  plugins/panels.rs      panels plugins open (`panels` interface), focus,
                         UiEvent
  plugins/processes.rs   programs plugins run (`process` interface),
                         `Programs` permissions
  syntax/                tree-sitter: config.rs (languages, capture colors),
                         highlight.rs (colors for visible text), mod.rs (parsing)
  components/panel.rs    drawing a panel: flat widget list → tree → iced
  components/list.rs     key-driven lists (`list-view`): moving, actions,
                         keeping the highlight across new content
  plugins/timers.rs      plugins' timers (`set-timer`), woken by `App`
  components/status_bar.rs  the status bar: host + plugin segments, `arrange`
  components/key_hint.rs the box (and cat, `assets/cat.svg`, needs iced's
                         `svg` feature) of keys that can follow a prefix:
                         `Registry::prefix_options` → `Core::key_hint`,
                         cleared each key, drawn by `App::view` in a stack
  components/            widgets: text_editor/ (Editor storage + view),
                         menu.rs, tree_menu.rs, keys.rs (Kakoune key notation)
plugins/
  core/                  modes, motions, editing, dot shifting, merging, undo;
                         ast mode: every syntax tree selection (nodes via
                         `syntax.node-*`, text objects via textobjects.scm)
  text-tools/            sort-lines, duplicate-line, count-words, event hooks
  files/                 ranger-style file manager, buffer list and switching
  git/                   git: jobs (running git), status panel, signs/hunks,
                         diff buffers, commit, history, remote, blame,
                         conflicts
  markdown/              Markdown previews: in a panel (the example user of
                         panels) and inline (src/inline.rs, of decorations)
  themes/                Rosé Pine and Catppuccin, through the themes API
  conceal/               Vim-style conceal for any language, from
                         queries/<language>/conceal.scm
  lsp/                   language servers (rust-analyzer by default), built
                         from Arrow's parts: server.rs (framing, requests),
                         text.rs (positions, URIs, edits), features.rs,
                         lens.rs (code lenses)
  claude/                Claude Code: chat panel, and an MCP server (through
                         `arrow mcp-bridge`) exposing buffers, the selection,
                         edits for approval and permission prompts
  lens/                  Lapce-style code lens: the outline full size, other
                         lines shrunk (line-style scales down to 10%), from
                         queries/<language>/lens.scm or indentation
  config-example/        an example config plugin (built, not bundled; tests
                         load it)
tests/fixtures/          demo tree-sitter grammar + config used by syntax tests
```

## Design rules

- **The host only stores and draws.** `Editor::replace` doesn't move dots,
  merge them or keep the final newline. The core plugin does that (its `edit`
  shifts every dot). The host's one rule is that dots stay inside the text and
  there is always at least one. Behaviour belongs in a plugin, not in the host.
  - **Exception: mechanical helpers for speed.** These are things that would
    be slow across the wasm boundary. Plugins still decide when to use them:
    - `edit` replaces text and shifts dots by core's rule
      (`Editor::replace_shifting`);
    - `line-start`, `line-end` and `line-index` use the rope's line index;
    - undo snapshots (`src/plugins/snapshots.rs`) are rope clones with a
      revision counter;
    - decorations (`text_editor/decorations.rs`) shift with the text in
      `Editor::replace` (dropped where an edit touches them, all cleared by
      `restore`), so they're never drawn over the wrong text;
    - `syntax.captures` runs plugins' queries over the host's tree, and
      `node-covering` / `node-children` step through it a node at a time
      (`SyntaxTree` in `syntax/query.rs`).
  - **Keep the core plugin off the slow paths.** Never copy the whole buffer
    into it (`slice(0, len)`) and never loop over `char-at`. Use the helpers,
    or core's `char_at` window, which must be cleared (`forget_window`) after
    any change to the text.
- **Positions are character indices**, not bytes. A dot is a selection
  `min(anchor, cursor)..=max(anchor, cursor)`. The last dot is the primary one.
  Tree-sitter uses bytes, so `syntax::input_edit` converts between the two.
- **Text is a `ropey::Rope`** built with `unicode_lines` off, so only `\n` ends
  a line. Cloning is cheap, which the window's `Frame` snapshot relies on.
- **Buffers end with `\n`.** The core plugin keeps this, and the files plugin
  adds one when it loads a file.
- **Async model:** `App` moves the `Session` into an iced `Task` for each batch
  of key presses and gets it back in `Message::Done`. Keys pressed in the
  meantime wait in `App::inbox`, and the view draws `Frame`. Plugin calls use
  wasmtime `call_async`: they yield every epoch tick and are interrupted after
  `CALL_TICKS` (init: `INIT_TICKS`). A plugin that traps or times out is
  disabled for the rest of the run.
- **During a plugin call, `Core` is moved into that plugin's store**
  (`PluginHost::call`). Plugins can't call each other directly: `run-command`
  is queued, and `Session::follow_up` runs it after the call returns (capped
  at `MAX_FOLLOW_UPS`).
- **Buffers:** `Core::editor` is the current buffer, and the others live in
  `Core::hidden`. The editor API always works on the current buffer. The mode
  is shared by all buffers. Ids are never reused. Each buffer has its own core
  plugin undo history (`follow_buffer`) and its own syntax tree (`Syntax`
  keyed by `BufferId`). The yank register is shared.
- **Syntax:** user grammars are `.wasm` files in `<config>/grammars/`, chosen
  by the config plugin's `add-language` from the buffer name's extension.
  Queries are in `<config>/queries/<lang>/highlights.scm`. When the config
  changes languages or capture colors (`Settings::syntax_revision`),
  `update_syntax` rebuilds `Syntax`. Each batch's edits are reparsed
  incrementally in `Session::update_syntax`; only visible lines are
  highlighted. `update_syntax` also runs at the start of `Session::dispatch`,
  so plugins handling any event query a tree that matches the text: each
  buffer's `TextEditor::syntax_tree` carries the editor revision it was parsed
  at, and `captures` refuses a stale one. Plugin query files are
  `<config>/queries/<lang>/<name>.scm` (names only, no paths). tree-sitter brings its own wasmtime (48), separate from the
  plugin engine (50).
- **Saving is the host's job.** `write` is an app command, next to `quit`, in
  `session/mod.rs`. Plugins can bind it or `run-command` it, but they can't
  write files themselves. So is reading files again: `reload` (`!` forces)
  and `reload-all` (unmodified buffers only) use `write::reload_buffer`,
  which `restore`s the text and marks it saved; git runs `reload-all` after
  anything that changes files on disk. `open-file` (files plugin) takes
  `path:line[:col]`. A buffer's name is its path relative to the working
  directory. Names in `*stars*` aren't files. Paths with `..` or absolute
  paths are refused. Writes go to a temporary file, which is then renamed over
  the target.
- **Unsaved changes:** `Editor::is_modified` compares the text with the copy
  kept at open or save (`mark_saved`), with a revision counter as the fast
  path. `Session::start` marks the startup text saved, so core's final-newline
  edit doesn't count. The `[+]` in the status bar, `buffer-info.modified`, and
  the files plugin's refusal to close a modified buffer (`discard-buffer`
  forces it) all come from this.
- **The terminal belongs to `App`, not `Session`.**
  - **Why:** it keeps running and drawing while a task holds the session.
  - **Shell:** `portable-pty` (ConPTY on Windows) runs it, and `vt100` keeps the
    screen. Two threads report output and exit as `terminal::Event`s, which
    `Task::run` turns into `Message::Terminal(generation, _)`. Events from a
    replaced shell (an older generation) are ignored.
  - **Commands:** `terminal` and `terminal-toggle` are app commands. They only
    set `Session::terminal_request`. `terminal` with an argument is
    `TerminalRequest::Run`: `Panel::run` shows the terminal and types the
    line and Enter without taking the keys (code lenses use it).
    `Session::press_all` stops the batch
    there and returns the remaining keys, and `App` gives them to the terminal.
  - **Keys:** while the terminal has focus, `App::pump` sends keys straight to
    `Panel::press`. Ctrl-t (back to the editor) and Alt-t (hide) are the only
    keys the shell never sees.
  - **Cursor queries:** ConPTY asks where the cursor is while PowerShell
    starts, and waits for the answer. `Replies` in `terminal/mod.rs` answers.
    Don't remove it.
  - **Transcript:** raw output is appended to `<config>/state/terminal.log`.
    On the next start its tail (256 KiB, cut at a line) is replayed before the
    new shell's output.
- **Startup is plugin compilation, so it is cached.**
  - **The cache:** compiled plugins (bundled and user) are saved in
    `<cache>/plugins/<hash>.cwasm`, where `<cache>` is `config::user_cache_dir`
    (`%LOCALAPPDATA%\arrow\cache`). The hash covers the plugin's bytes and
    wasmtime's engine compatibility hash, so any change just misses.
  - **Loading:** a stale or damaged entry is compiled again. Tests pass no
    cache (`Session::start(_, false)`), so they never touch the user's folder.
  - **Debug builds:** `Cargo.toml` sets `opt-level = 3` for every dependency
    (`[profile.dev.package."*"]`); only Arrow's own code is unoptimised.
    Unoptimised Cranelift made debug startup take seconds, and unoptimised
    iced (text shaping, drawing) and tree-sitter made moving through a file
    lag, since every key press redraws.
  - **Numbers:** startup in debug was 2.7 s; it is now 0.3 s on a first
    launch and under 20 ms afterwards.
  - **Changing engine settings** in `plugins::engine` is fine: the
    compatibility hash changes, so old entries miss.
  - **Shown while loading:** "loading plugins…" in the status bar until the
    session arrives. Keys typed meanwhile wait in `App::inbox`.
- **Plugin sandboxing:**
  - **Default:** plugins get stdout and stderr only.
  - **`Access` widens it:**
    - `read_working_dir` gives read-only access to the working directory (the
      files plugin).
    - `programs` lists what a plugin may run through the `process` interface.
  - **Bundled plugins** get theirs from `BUNDLED` in `src/plugins/mod.rs`. The
    git plugin may run `git`.
  - **User plugins** (`<config>/plugins/*.wasm`) never read files, and run only
    what the config plugin allows them (`config.allow-programs`). A bare name
    allows only that bare name, resolved on the PATH; a path allows only that
    exact path. `PluginHost::apply_permissions` runs after every plugin call,
    so a grant takes effect straight away.
- **Configuration is a plugin, not files.** There are no TOML files.
  - **Loading:** `<config>/config.wasm` loads after the bundled plugins (so
    it can rebind their keys) and before the user's others (so its
    permissions apply to them). `PluginHost::load_config` records its index
    in `Core::config_plugin`.
  - **The `config` interface** is open to every plugin in the WIT, but
    `HostState::config_core` refuses anyone but the config plugin.
  - **Where settings go:** languages, terminal settings and permissions go
    on `Core::settings`, each with a revision counter that the
    session (syntax) or `App` (terminal) compares to apply changes. The
    status layout goes straight on `Core::status.layout`.
  - **Colors** are drawn from `src/theme.rs`: a global `Palette` of named
    slots (`palette!` macro), read with `theme::palette()` when drawing.
    Drawing code must not hard-code colors; add a slot instead (and give it
    a color in each family in `plugins/themes`). The palette's defaults are
    Rosé Pine Dawn, the default theme, shown while plugins load (as are the
    syntax defaults in `syntax/config.rs`); a test checks the bundled Dawn
    theme matches them.
  - **Themes** come from plugins (`themes` interface, any plugin) and are
    kept on `Core::themes` (`src/plugins/themes.rs`) with their owner; only
    the owner replaces one, and a disabled plugin's go. The config plugin
    only chooses one by name (`config.use-theme`, default
    `rose-pine-dawn`), which may be offered later; `Session::start_with`
    reports it if nothing offered it. A theme can have a `base`, resolved
    bottom-up over the defaults. `Themes::apply` runs after every plugin
    call: on a change it `theme::replace`s the palette and puts the capture
    colors in `Settings::syntax_colors` (bumping `syntax_revision`).
  - **Tests** use `Session::start_configured(text, EXAMPLE_CONFIG)` with the
    example config built by `build.rs`.
- **Language servers** (`plugins/lsp`) use no LSP-specific host support:
  diagnostics are decorations, completion/code actions/symbols are menus,
  references and the diagnostics list are key-driven lists, hover is a
  widget panel (rendered with `plugins/markdown/src/render.rs`, compiled in
  through `#[path]`), signature help is a status segment, inlay hints are
  text after the line, code lenses (`lens.rs`) are gutter signs plus text
  after the line, run from a menu (rust-analyzer runnables go to the
  terminal; it only offers them because `server.rs` advertises the
  `experimental.commands` it can carry out). Documents are sent whole after a pause (`sync`
  timer). Positions ask for `utf-32` and fall back to UTF-16
  (`text::Lines`). Workspace edits switch to open buffers for a moment, and
  open other files one by one through `open-file` (continuing on its
  `command-executed`). `editor.working-dir` gives the root for URIs. Config
  comes from `lsp-configure` JSON; the plugin is bundled allowed to run
  `rust-analyzer`.
- **`arrow mcp-bridge`** (`src/mcp_bridge.rs`): `main` runs it before iced
  when the first argument is `mcp-bridge`. The process API maps the bare
  program name `arrow` (`processes::SELF_PROGRAM`) to `current_exe`, so a
  plugin allowed `arrow` can start it. `serve` prints one JSON line (port and
  the MCP config file it wrote, which names `connect` with a random token),
  then copies lines between its stdio and the client's connection. The
  Claude plugin is bundled with programs `claude` and `arrow`.
- **Timers** (`src/plugins/timers.rs`): `set-timer` keeps (plugin, name,
  due) on `Core::timers`. After each `Message::Done`, `App` sleeps on a
  thread until the earliest (`wake_at`, `App::timer_wake`) and sends
  `Message::Tick`, which queues `External::Timers`; `Session::deliver` sends
  each due one to its owner as `Event::Timer`. They're one-shot: plugins set
  them again to repeat. Session tests fire them in `deliver_until`.
- **Gutter signs and text after lines** are `LineStyle::sign` / `after`:
  the editor view reserves a two-character sign column while any line has a
  sign (`Decorations::has_signs`), and appends the after-text as an italic
  span.
- **Panels** (`src/plugins/panels.rs`, drawn by `src/components/panel.rs`):
  - **Where state lives:** panels are on `Core::panels`, because plugins
    change them during calls. Only the owner can change or close one; a
    disabled plugin's panels close. There are at most 8 per plugin and 10,000
    widgets per panel.
  - **Content** (`panels::Content`) is widgets, a buffer, or a host-run `Menu`,
    `TreeMenu` or `List`. A `List`'s keys go through `Panels::menu_key` like
    a menu's (`j`/`k` move; its actions return `MenuKey::Chosen`; others fall
    through to the panel's keys), and `set_content` carries the highlight
    over (`List::keep_place`). `list` is a WIT keyword, so the variant is
    `%list`.
  - **Menus are panels.** `open-menu` and `open-tree-menu` fill the menu slot
    (`Panels::open_slot`): one bottom panel, reused, so a new menu replaces
    the last, and focused. The menu itself still filters, moves and draws in
    the host, with no plugin call per key: `Panels::menu_key` hands it keys
    and removes the panel when it closes.
  - **Tree menus:** `Session::expand_trees` serves their requests for a
    branch's children, and `add-tree-nodes` fills the caller's tree panels.
  - **No separate menu path:** there's no menu field on the session, and no
    menu code in `App`, `Frame` or `handle_key`. Tests reach menus through
    `Panels::menu()` / `tree()`.
  - **Drawing:** `App::view` lays them out in `with_panels`: bottom panels
    under the editor, then left and right beside that, with sizes as
    `FillPortion` percentages. The `Frame` snapshot clones the panels and the
    text of any buffer they show.
  - **Every area is clipped** (`.clip(true)`), the editor's text and status
    bar included, and dividers separate the editor from each panel. Editor
    lines don't wrap, so without clipping a long line is drawn over the panel
    beside it. Keep the clipping when changing the layout.
  - **Widget trees:** a widget's parent must be a column or row earlier in the
    list. Otherwise it's drawn at the top level, which also rules out cycles.
    Text inside a row shrinks to fit; elsewhere it fills the width.
  - **UI events:** iced widgets need messages they can clone, and `Message`
    can't be cloned, so panels produce `UiEvent`s that `App` maps into
    `Message::Ui`. These are batched with program output in `App::outputs` as
    `External`, and `Session::deliver` sends them to the owner. For `Closed`,
    the panel is removed before the owner hears.
  - **Typed text** is kept in `App::typed`, tagged with the panel revision it
    was typed against. New content from the plugin (a new revision) puts the
    plugin's value back.
  - **Text areas** (iced `text_editor`) keep their `Content` in `App::areas`,
    synced with the panels on every `Message::Done` (`panel::sync_areas`):
    the text is replaced only when the plugin's `value` changes, so a panel
    redrawn while the user types keeps the typing. Their edits and Ctrl-Enter
    come out of `panel::view` as `PanelMessage::Edit`/`Submit` (not
    `UiEvent`s; no plugin call per key), and `Submit` empties the box and
    sends `submitted`. `focus-input` queues `Panels::take_input_focus`, which
    `App` turns into iced `operation::focus` on `panel::input_id`.
  - **Clicks:** `with_panels` wraps each panel, and the editor, in a
    `mouse_area`, so a click gives that area the keys. It reports
    `Layout::Focus`, which becomes `Message::Focus` and then
    `External::Focus`, handled by `Session::deliver` itself; no plugin hears
    of it. The layout has its own cloneable `Layout` message type for the
    same reason panels have `UiEvent`.
  - **Keys:** `Session::handle_key` sends keys to the focused panel. `Ctrl-w`
    (`panel-focus`) always cycles; then the panel's mode gets the key; then
    the host's keys apply (scroll, `q`, `Esc`). Scrolling is queued in
    `Panels::take_scrolls`, and `App` turns it into iced `scroll_by`/`snap_to`
    tasks on `panel::scroll_id`.
  - **Panel sizes are a `u8` percentage, not a float:** the core plugin
    derives `Eq` on every WIT type, and floats can't be `Eq`.
- **The status bar** (`src/components/status_bar.rs`, `src/plugins/status.rs`):
  - **Drawing:** it's drawn by `App` (`editor_area`), not by the text editor
    widget, because it needs `Core` data. The `Frame` snapshot carries the
    status data and the buffer id.
  - **The host's segments** (`message`, `file`, `position`, `selections`,
    `mode`) are computed from the `Editor` on every draw.
  - **Plugins' segments** live in `Core::status`, filed as `<plugin>.<id>`.
    Only the owner can replace or remove one; a disabled plugin's are removed.
    There are at most 16 per plugin.
  - **Placement** is decided by `arrange`, a pure function that's easy to
    test. It applies the hide list, then sides; listed segments sit at the
    edge in listed order, the rest further in by priority (higher nearer the
    edge). It then drops the lowest priority (listed ones last) until the
    estimated widths fit. The message isn't measured: it takes what's left
    and is cut off.
  - **Look:** Powerline-style blocks, colored by distance from the edge
    (`shades`; the mode keeps its badge color). The arrows between blocks
    are drawn as canvas triangles (`Arrow`, which needs iced's `canvas`
    feature), not Powerline font glyphs, so they work in any font. Default
    layout: mode 100 and file 85 on the left (the git plugin's branch is 90,
    between them); position 90 and selections 60 on the right.
  - **Clicks** on a segment become `Layout::Run`, then `Message::Run`, then
    `External::Run`, and `Session::deliver` runs the command as if typed.
- **Programs plugins run** (`src/plugins/processes.rs`):
  - **Threads:** each program has stdout and stderr reader threads, a
    supervisor that sends `Exited` after both readers finish, and a stdin
    writer thread, so `write` never blocks.
  - **Delivery:** events go to `Session::process_events`. `App` takes that
    receiver once, streams it as `Message::Process`, keeps a batch in
    `App::outputs`, and hands it to `Session::deliver` with the next batch
    (even while the terminal has the keys).
  - **`deliver`** sends each event only to the owning plugin, with no
    subscription needed. It wraps each in `observe`/`emit_changes`, so the
    owner's edits cause events, as a command's would.
  - **Cleanup:** an exited program is removed from the registry. Dropping a
    `Process` kills it. A plugin disabled after an error has its programs
    stopped.
  - **Limits:** at most 16 programs per plugin. On Windows they start with
    `CREATE_NO_WINDOW`, so no console window flashes up.

## Common changes

**Adding or changing a host function:**
1. Edit the interface's file in `wit/` (a new interface gets a new file, and
   an `import` in `wit/world.wit`). Bump the `package arrow:plugin@x.y.z`
   version in `wit/world.wit` when the
   change breaks existing plugins.
2. Implement it in `src/plugins/host_api.rs`, with state on `Core` or
   `Registry` (registry fields are private; add a method).
3. Bundled plugins pick up the new bindings on the next build.

**Adding a bundled plugin:** create `plugins/<name>/` as a `cdylib` crate using
`wit-bindgen` with `path: "../../wit"`. Add it to the workspace `members` in
`Cargo.toml`, to `BUNDLED` in `build.rs`, and to `BUNDLED` in
`src/plugins/mod.rs` as `(name, bytes, reads working dir, programs it may
run)`. Load order matters: core comes first. A new event variant in the WIT
breaks any plugin whose `on_event` matches every case, so give those a `_` arm.

**Writing tests:**
- Session tests (`src/session/tests.rs`): `app(text)` starts a session with the
  bundled plugins. `type_keys(&mut app, "ione<esc>")` takes Kakoune notation.
  `run(&mut app, "open-file", "Cargo.toml")` runs a command with everything
  that follows it.
- `app()` turns the LSP plugin's rust-analyzer off (`lsp-configure` with
  `{"rust": null}`), so opening Rust files in tests doesn't index the
  project. `rust_analyzer_works_through_the_lsp_plugin` is `#[ignore]`d and
  runs the real server (about 45 s): `cargo test -- --ignored`.
- Tests run from the repo root, so the files plugin sees the real tree
  (`src/main.rs`, `Cargo.toml`, `tests/fixtures/...`).
- Tests that write files use `test_dir(name)`, which gives an empty folder
  under `target/arrow-test-writes/`. Never write to tracked files in a test.
- Syntax tests use the demo grammar in `tests/fixtures/syntax`. To rebuild it,
  use the command in `tests/fixtures/grammar-demo/grammar.js`.

## Gotchas

- When editing files with a script (Python or a heredoc in this shell), a
  `\n` inside a replacement string has turned into a real newline and broken
  Rust string literals. Use the Edit tool for any edit containing `\n`.
- `Core` has private fields, so build it with `Core::new(editor, app_commands)`
  rather than struct-update syntax.
- The session test that opens `src/main.rs` checks the file's first line
  (`//! Arrow`). Changing that line breaks the test.
