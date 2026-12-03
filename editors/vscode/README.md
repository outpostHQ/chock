# chock for VS Code

This extension shows copied code while you type. It starts `chock lsp` in the folder that you
open. For each place of the file that another place of the tree also says, you get:

- a diagnostic, which names the other places;
- an action, which opens each other place;
- a lens above the place, which says how many places say it and opens the next one.

chock reads C, C#, Dart, F#, Go, JavaScript and TypeScript, PHP, Python and Rust. It reads the
tree once, and again after each save, so an answer comes in some milliseconds.

## Install

1. Install chock: `cargo install chock`.
2. Install the extension from `chock-<version>.vsix` of a chock release: in VS Code, run
   **Extensions: Install from VSIX...**.

If `chock` is not on your `PATH`, set `chock.path` to the program.

## Test

`npm test` runs the extension in a real VS Code. Set `CHOCK` to the chock program that it starts.
On a machine with no display, run it as `xvfb-run -a npm test`.
