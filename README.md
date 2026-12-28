# tdr (tui_doc_reader)

A TUI viewer for reading Markdown and AsciiDoc comfortably in the terminal. Written in Rust.

The in-app messages and help are currently in Japanese.

- Renders Markdown (`.md` `.markdown`) and AsciiDoc (`.adoc` `.asciidoc` `.asc`)
- Syntax highlighting for code blocks (syntect)
- Draws every Mermaid diagram type, as images on Ghostty / kitty and as text art elsewhere
- Follows links (external URLs open in the browser, other md/adoc files open in the viewer, `#heading` jumps)
- nvim-style keys (hjkl, `v` / `V` / `y`, `Ctrl+o` / `Tab` for back and forward)
- Shows an explorer-style file tree in the left pane when given a directory
- Mouse support

## Installation

Requires [Rust](https://rustup.rs/) 1.95 or later.

```sh
cargo install --git https://github.com/kimura-apg/tui_doc_reader --locked
```

This creates `~/.cargo/bin/tdr`. If you get `command not found`, add `~/.cargo/bin` to your `PATH`.

### Shell completion (zsh)

On its first run `tdr` writes `~/.config/tdr/completion.zsh` and appends one line to `~/.zshrc` (or `$ZDOTDIR/.zshrc`) that sources it. Run `exec zsh` afterwards. `Tab` then completes `update`, `config`, `completions` and Markdown / AsciiDoc files. If you remove the line, it is not added again; delete `completion.zsh` to set it up anew. `tdr completions zsh` prints the script.

For development, clone the repository and install from the clone.

```sh
git clone https://github.com/kimura-apg/tui_doc_reader ~/Development/tui_doc_reader
cargo install --path ~/Development/tui_doc_reader --locked
```

To uninstall, run `cargo uninstall tui_doc_reader`.

## Usage

```sh
tdr README.md         # open a file (`e` shows the tree of its directory)
tdr docs/             # open a directory (tree on the left, document on the right)
tdr samples/index.md  # sample documents for trying things out
```

Line numbers appear on the left edge. The current line is highlighted only in the line number column, not in the text.

## Updating

```sh
tdr update
tdr -v   # version and commit
```

If a clone exists at `~/Development/tui_doc_reader` (override with the `TDR_DIR` environment variable), this runs `git pull --ff-only` and reinstalls with `cargo install --path`. Without a clone, it installs the latest version with `cargo install --git`. `git` and `cargo` are required. If uncommitted changes in the clone block the pull, set them aside first.

## Key bindings

### Document pane

| Key | Action |
|---|---|
| `j` / `k` / `↓` / `↑` | Move down / up one line |
| `h` / `l` / `←` / `→` | A link on the current line is highlighted. If there are two or more, select the previous / next one. Otherwise move one column (scrolls sideways in horizontal scroll mode) |
| `0` / `$` | Start / end of line (left / right edge in horizontal scroll mode) |
| `n` / `N` | Next / previous line with a link |
| `Space` | Follow the link at the column cursor (or the first link on the line) without a menu. Pages down on lines without links |
| `Enter` | List the actions for the line (open / copy link / copy line) |
| `g` / `G` | Top / bottom |
| `Ctrl+d` / `Ctrl+u` | Half page down / up |
| `PageDown` / `PageUp` | Page down / up |
| `Ctrl+o` | Go back |
| `Tab` (`Ctrl+i`) | Go forward |
| `v` | Start / cancel character selection |
| `V` | Start / cancel line selection |
| `y` | Yank the selection to the clipboard (only while selecting) |
| `Esc` | Cancel the selection |
| `w` | Toggle between fit-to-screen and horizontal scroll |
| `i` | INSERT at the current line |
| `:` / `;` | Open the command window |
| `?` | Show help |
| `q` / `Ctrl+c` | Quit |

Most terminals send the same input for `Ctrl+i` and `Tab`, so going forward works with `Tab`.

### Panes (when a tree is available)

| Key | Action |
|---|---|
| `Option+h` / `Option+l` (`Alt+h` / `Alt+l`) | Focus the tree / the document |
| `H` / `L` | Previous / next tab |
| `Ctrl+w`, click on `×` | Close the tab |
| `e` | Show / hide the left pane |

### Tree pane

| Key | Action |
|---|---|
| `j` / `k` | Move down / up |
| `Enter` | Expand or collapse a folder, open a file |
| `l` / `→` | Expand a folder, open a file |
| `h` / `←` | Collapse a folder; if already collapsed, go to the parent |
| `g` / `G` | Top / bottom |
| `Ctrl+o` / `Tab` | Back / forward |

### Action list (opened with `Enter`)

| Key | Action |
|---|---|
| `j` / `k` | Move the selection |
| `Enter` | Run |
| `Esc` / `q` | Close |

### Mouse

| Operation | Action |
|---|---|
| Click a line in the document | Select the line |
| Click a link | Follow it without a menu |
| Click a tree entry | Open a file, expand or collapse a folder |
| Click an action list item | Run it (clicking outside closes the list) |
| Wheel | Scroll the pane under the pointer |

## NORMAL and INSERT modes

The viewer is NORMAL mode. Press `i` to switch to INSERT at the current line and `Esc` to come back; the current mode is shown at the bottom left. The block you type in keeps its rendered look: markup such as `#`, `**`, link URLs, code fences and table bars is hidden, and typing it (for example `## ` or `**bold**`) formats in place. Files are still saved as plain Markdown or AsciiDoc. AsciiDoc tables with cell specifiers are edited as source, and Mermaid shows its source with a preview below.

| Key in INSERT | Action |
|---|---|
| `Esc` / `Ctrl+c` | Back to NORMAL |
| `Ctrl+o` | Command window |
| `Enter` | New block. Continues lists, quotes and Markdown table rows (on an empty item or row, leaves them) |
| `Alt+Enter` | Line break inside the block |
| `/` at the start of a word | Insert: `/h1` `/h2` `/h3` `/text` `/bullet` `/number` `/todo` `/quote` `/table` `/link` `/code` `/divider` `/mermaid` `/note` (`//` types a slash) |
| `Ctrl+k` | Insert a link, or edit the one under the cursor |
| `Ctrl+/` | Show / hide the source of the block |
| `Tab` / `Shift+Tab` | Next / previous table cell, or nest / un-nest a list item with its children |
| `Space` after a marker | `##`, `-`, `1.`, `[]`, `"`, ```` ``` ````, `---` at the start of a line become that block (full-width forms too) |
| `Ctrl+t`, click on a box | Toggle a checkbox |
| `Alt+↑` / `Alt+↓` | Move the block |
| `Ctrl+s` | Save (also works in NORMAL) |
| `Ctrl+z` / `Ctrl+y` | Undo / redo |

Leaving an INSERT in which you changed something also spells out, across the whole document, what INSERT shows but the renderer would drop: joined paragraph lines get a hard break (`\\`, or ` +` in AsciiDoc) and empty blocks become `&nbsp;` (`{nbsp}`). `u` or `Ctrl+z` undoes it.

Nothing is written until you save. NORMAL shows unsaved text, and each tab keeps its own unsaved text. Closing an unsaved tab asks whether to save, and quitting is refused while any tab is unsaved. If the file changed on disk since it was opened, saving needs a second try. Blocks you do not edit are written back unchanged.

## Tabs

Every file you open (from the tree, a link or `:e`) gets a tab at the top, or switches to the one it already has. A `●` marks unsaved text. `Ctrl+w` also closes the tab while in INSERT.

## Editing in NORMAL

These nvim keys change the unsaved buffer; `:w` writes it. A "line" is a line of the file, so a wrapped paragraph is deleted as a whole. Rows without a line of their own, such as table borders and diagrams, are left alone.

| Key | Action |
|---|---|
| `dd` / `yy` | Delete / copy the line (also copied to the clipboard) |
| `p` / `P` | Paste below / above |
| `V` then `d` / `y` | Delete / copy the selected lines |
| `o` / `O` | Add a list item, table row or block below / above and enter INSERT |
| `A` / `I` / `cc` | INSERT at the end / start of the line, or rewrite it |
| `u` / `Ctrl+r` | Undo / redo |
| `3dd`, `5j`, `12G` | Repeat count, or jump to a line |

## Editing the file tree

With the tree focused (`Option+h`), names are edited like text. Changes are only marked until you press `Space` and confirm with `y`. Nothing is overwritten, and deleted files go to `~/.local/share/tdr/trash`. Links in other documents are not updated.

| Key | Action |
|---|---|
| `i` / `a` | Rename (`Esc` or `Enter` finishes) |
| `o` | Add a file, or a folder with a trailing `/` |
| `dd` | Mark for deletion |
| `u` | Undo the last pending change |
| `Space` | Review and apply |

## Commands

`:` or `;` in NORMAL, or `Ctrl+o` in INSERT, opens a command window. `Tab` / `↑` / `↓` pick a completion, `Enter` runs it, `Esc` closes.

| Command | Action |
|---|---|
| `:w` | Save |
| `:q` / `:q!` | Quit (`!` discards unsaved changes) |
| `:wq` / `:x` | Save and quit |
| `:qa` / `:qa!` | Same as `:q` / `:q!` |
| `:e <file>` | Open a Markdown or AsciiDoc file (paths complete) |
| `:e!` | Discard changes and reload the file |
| `:edit` | Enter INSERT |
| `:toc <heading>` | Jump to a heading (names complete) |
| `:wrap` / `:nowrap` | Fit to screen / horizontal scroll |
| `:tree` | Show / hide the file tree |
| `:<number>` | Jump to a line |
| `:config` | Show and edit settings |
| `:help` | Show help |

## View modes and configuration

- Fit to screen (default): paragraphs, tables and code wrap to the screen width. Mermaid diagrams are not wrapped, so anything past the edge is cut off.
- Horizontal scroll (`w`): nothing wraps; paragraphs, tables, code and diagrams keep their natural width. Move with `h` / `l` or a horizontal wheel, and jump to the left / right edge with `0` / `$`.

`:config`, or `tdr config` from the shell, opens a settings screen (`j` / `k`, `Space` or click to change, `r` for the default). Each change is written to the config file at once, keeping comments, and applies immediately except `heading_font`, which applies from the next start.

The config file is `~/.config/tdr/config.toml` (`$XDG_CONFIG_HOME/tdr/config.toml` if `XDG_CONFIG_HOME` is set).

```toml
wrap = true   # false starts in horizontal scroll mode
tree = false  # true also shows the tree when opening a file
images = true # false keeps headings at the normal size
mermaid = "image"     # "ascii" draws diagrams as text
mermaid_theme = "dark" # dark / default / forest / neutral / base
nvim_images = false   # experimental: images inside nvim's :terminal
insert_numbers = true # false hides line numbers in INSERT
# heading_font = "/path/to/font.otf"
```

In Ghostty and kitty (outside tmux), heading levels 1 to 3 are drawn larger, as images. Other terminals, headings containing links or characters missing from the font use normal text. A heading stays large while you type it. The font is Hiragino on macOS and whatever `fc-match` returns for a bold Japanese sans elsewhere; over SSH it is looked up on the remote machine.

## Supported syntax

### Markdown

Headings, paragraphs, emphasis, strikethrough, inline code, links, images (shown as `▣ alt`), bullet / numbered / task lists, block quotes, tables, horizontal rules and fenced code.

### AsciiDoc

Headings (`=`), paragraphs, `*bold*` `_italic_` `` `code` `` `#highlight#`, superscript `^x^` / subscript `~x~`, `link:` / `xref:` / `mailto:` / `<<id,text>>` / bare URLs, `kbd:` / `btn:` / `menu:`, footnotes, `image:` / `image::`, `[#id]` / `[[id]]` anchors.

- Blocks: `----` source blocks (`[source,lang]`), `....`, quotes (`____` / `[quote]` / `>`), `[verse]`, `====` / `****` / `--`, admonitions (`NOTE:` / `[NOTE]`), indented literal paragraphs
- Lists: bullet, numbered, description lists (`term::`), `+` continuation, callouts
- Tables: cell specifiers (column and row spans, alignment, `s` `e` `m` `h` `a` `l`, `3*`), `cols`, `header` / `footer`, nesting, CSV / TSV / DSV
- Document: attribute definitions and `{name}` substitution, `ifdef` / `ifndef`, `include::` (relative paths, `leveloffset`), `:toc:`, `:sectnums:`

### Mermaid

A ` ```mermaid ` fence (`[mermaid]` + `----` in AsciiDoc). Diagrams are drawn by [merman](https://github.com/Latias94/merman). On Ghostty / kitty (outside tmux) they are images; inside nvim's `:terminal` that needs the experimental `nvim_images = true`, which sends image data straight to the terminal nvim runs on (needs `termguicolors`; the screen may glitch). set `mermaid = "ascii"` for text art. Icon packs such as `logos:` are not bundled: run `tdr icons add logos` (needs `curl`; saved under `~/.config/tdr/icons/`, any Iconify JSON placed there works) or images show `?`. Text art leaves icons out.

Pictures use `mermaid_theme`; single colours can be overridden with Mermaid `themeVariables` names in a section at the end of the config file:

```toml
[mermaid_colors]
background = "#1e1e2e"
primaryColor = "#313244"
primaryTextColor = "#cdd6f4"
lineColor = "#89b4fa"
# architecture diagrams
archGroupBorderColor = "#6c7086"
archEdgeColor = "#89b4fa"
archEdgeArrowColor = "#89b4fa"
```

`mermaid_theme = "base"` follows these overrides most closely. In AsciiDoc, `image::x.svg[]` with `x.mmd` next to it draws the diagram in place of the image.

- `graph` / `flowchart`: always drawn top to bottom (`LR` too). Edges between adjacent levels are drawn as lines; edges that skip levels or form cycles are listed below the diagram
- `sequenceDiagram`: participants, sync / async / dashed messages, self messages
- Other diagram types are shown as their source in a code block

## Limitations

- Table cells wrap to fit the screen. With so many columns that one would fall below two cells wide, the right side is cut off
- Yanked text includes display prefixes such as the `• ` of bullets, the `▎ ` of quotes and code block padding. Lines wrapped for display are yanked as separate lines
- Selecting a range by mouse drag is not supported
- AsciiDoc is handled by a custom parser. `ifeval` is always treated as true, and the `lines` / `tags` options of `include::` are not supported
- The clipboard requires one of `pbcopy`, `wl-copy` or `xclip`

## Development

```sh
cargo build
cargo test
```

## License

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
