#!/bin/sh
# Writes the VS Code extension and the JetBrains plugin to the folder named, as a release holds
# them. Run `npm ci --ignore-scripts` in editors/vscode first.
set -eu
out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/vscode"
version=$(node -p "require('./package.json').version")
cp ../../LICENSE LICENSE
trap 'rm -f "$here/vscode/LICENSE"' EXIT
npx --no-install vsce package --out "$out/chock-$version.vsix"
cd "$here/jetbrains"
./gradlew buildPlugin --no-daemon -q
cp "build/distributions/chock-$version.zip" "$out/chock-jetbrains-$version.zip"
