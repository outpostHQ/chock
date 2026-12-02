// Runs the suite in a real editor: a new workspace with two files that say the same, and the
// chock that `CHOCK` names (`chock` on PATH when it names none).
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { runTests } = require("@vscode/test-electron");

const COPY = `fn total(price: u32, tax: u32) -> u32 {
    let total = price + tax;
    if total > 100 { return total - 10; }
    total * 3
}
`;

async function main() {
  const workspace = fs.mkdtempSync(path.join(os.tmpdir(), "chock-vscode-"));
  fs.writeFileSync(path.join(workspace, "a.rs"), COPY);
  fs.writeFileSync(path.join(workspace, "b.rs"), COPY);
  fs.mkdirSync(path.join(workspace, ".vscode"));
  const settings = { "chock.path": process.env.CHOCK || "chock" };
  fs.writeFileSync(path.join(workspace, ".vscode", "settings.json"), JSON.stringify(settings));
  try {
    await runTests({
      extensionDevelopmentPath: path.resolve(__dirname, ".."),
      extensionTestsPath: path.resolve(__dirname, "suite.js"),
      launchArgs: [workspace, "--disable-extensions", "--disable-workspace-trust"],
    });
  } finally {
    fs.rmSync(workspace, { recursive: true, force: true });
  }
}

main().catch((why) => {
  console.error(why);
  process.exit(1);
});
