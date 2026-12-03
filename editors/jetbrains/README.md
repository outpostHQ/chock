# chock for JetBrains IDEs

This plugin shows copied code while you type. It starts `chock lsp` in the folder of the project
that you open. For each place of the file that another place of the tree also says, you get:

- a warning, which names the other places;
- an action, which opens each other place;
- from version 2026.1 on, a lens above the place, which says how many places say it and opens
  the next one.

chock reads C, C#, Dart, F#, Go, JavaScript and TypeScript, PHP, Python and Rust. It reads the
tree once, and again after each save, so an answer comes in some milliseconds.

The plugin uses the language server support of the IntelliJ Platform. It runs in JetBrains IDEs
from version 2025.2 on, but not in IntelliJ IDEA Community Edition 2025.2, open-source builds of
IntelliJ IDEA, or Android Studio.

## Install

1. Install chock: `cargo install chock`.
2. Install the plugin from `chock-jetbrains-<version>.zip` of a chock release: in
   **Settings | Plugins**, open the gear menu and select **Install Plugin from Disk...**.

The plugin starts the program that the `CHOCK` environment variable names, or else `chock` from
your `PATH`.

## Test

`./gradlew test` runs the plugin in a real IntelliJ IDEA. Set `CHOCK` to the chock program that it
starts. `./gradlew buildPlugin` writes the `.zip` file to `build/distributions`.
