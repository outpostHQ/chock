// What a person sees in the editor: a diagnostic on a copy while they type, an action and a lens
// that open the other place.
const assert = require("node:assert");
const vscode = require("vscode");

/** The first answer of `ask` that is not empty, asked again until it comes. */
async function until(what, ask) {
  for (let tries = 0; tries < 300; tries += 1) {
    const answer = await ask();
    if (answer && answer.length !== 0) return answer;
    await new Promise((done) => setTimeout(done, 100));
  }
  throw new Error(`no ${what} after 30 s`);
}

function copies(uri) {
  return vscode.languages.getDiagnostics(uri).filter((told) => told.source === "chock");
}

async function run() {
  const root = vscode.workspace.workspaceFolders[0].uri;
  const kept = vscode.Uri.joinPath(root, "a.rs");
  const editor = await vscode.window.showTextDocument(kept);
  const [told] = await until("diagnostic", () => copies(kept));
  assert.match(told.message, /^copied code \(identical\): also at b\.rs:1-5$/);

  const whole = new vscode.Range(0, 0, editor.document.lineCount, 0);
  await editor.edit((edit) => edit.delete(whole));
  await until("change", () => (copies(kept).length === 0 ? [true] : []));
  await vscode.commands.executeCommand("undo");
  await until("diagnostic after the undo", () => copies(kept));

  const actions = await vscode.commands.executeCommand(
    "vscode.executeCodeActionProvider", kept, told.range);
  assert.ok(actions.some((action) => action.title === "Open the copy at b.rs:1-5"), "an action");
  const lenses = await until("lens", () =>
    vscode.commands.executeCommand("vscode.executeCodeLensProvider", kept));
  const lens = lenses.find((each) => each.command?.title.startsWith("copied code"));
  assert.equal(lens.command.title, "copied code (identical), 2 places: open b.rs:1-5");
  await vscode.commands.executeCommand(lens.command.command, ...lens.command.arguments);
  const shown = () => vscode.window.activeTextEditor?.document.uri.path.endsWith("/b.rs");
  await until("open copy", () => (shown() ? [true] : []));
  console.log("chock: the editor showed the copy while you type, and its action and lens opened b.rs");
}

module.exports = { run };
