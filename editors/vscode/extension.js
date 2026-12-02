// Starts `chock lsp`, so that the editor shows copied code while you type. The server knows which
// files it reads and gives the diagnostics, the actions and the lenses; this file only starts it.
const vscode = require("vscode");
const { LanguageClient } = require("vscode-languageclient/node");

let client;

async function activate() {
  const command = vscode.workspace.getConfiguration("chock").get("path", "chock");
  const server = { command, args: ["lsp"] };
  client = new LanguageClient("chock", "chock", server, {
    documentSelector: [{ scheme: "file" }],
  });
  try {
    await client.start();
  } catch (why) {
    const install = "Install chock with `cargo install chock`, or set `chock.path`.";
    vscode.window.showErrorMessage(`chock lsp did not start (${why.message}). ${install}`);
  }
}

function deactivate() {
  return client?.stop();
}

module.exports = { activate, deactivate };
