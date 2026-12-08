# Changelog

Notable changes to chock. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.28.0] - 2026-12-08

- **CI parts of about the same time:** `--mutest-partition` and `--miri-partition` weigh each file or
  test by its time in `.chock/part-times.json`; each `.chock/mutest-kills.json` row gives its `ms`.

## [0.27.0] - 2026-12-08

- **Newest tools:** cargo-crap 0.11.0 and cargo-llvm-cov 0.9.4. cargo-crap now gives code that
  no coverage run compiled, such as another system's, no coverage; chock judges no such function.

## [0.26.1] - 2026-12-07

- **serde_json 1.0.157, for RUSTSEC-2026-0649 and -0650,** taken before it is 3 days old.

## [0.26.0] - 2026-12-07

- **mutest runs in a copy of the tree.** A mutant that writes where an emptied path points, or
  walks up to a repository and stages a file, reaches the copy and not the project or its index.
  The copy holds the files the repository tracks or would add, outside every repository, and it
  builds in the project's own target directory. A copy kept between runs copies only what changed.
- **mutest runs the nextest setup scripts first.** Each script a rule of the profile names runs
  once, in the order the file defines them, and the tests get what it writes to `NEXTEST_ENV`. A
  script that fails stops the gate and is named. A rule's filter and platform are not read.
- **A passing mutest run names the survivors its record holds,** as leads that `chock explain
  mutest` lists, so CI can show what is left to kill.
- **`chock copies` reads a Rust `#[derive(…)]` list as words of the language.** Two types that
  need the same traits have the same derive, as two files that need the same modules have the same
  imports, so types that share a derive and no field are no copy. On the judged Rust copies it
  finds the same 214 of 219 and reports no judged non-copy.
- **`fmt` finds an unformatted file on Windows, and under a root reached through a link.** cargo
  fmt names each file by its canonical path (`\\?\D:\…` on Windows), which chock read as a file
  outside the tree, so the gate passed. It now matches the file against the canonical root too.
- **In JSON, a gate's `fix` comes after `cannot_run_reason`, and its `findings` come last,** so a
  long list no longer hides the fields after it. No field changed its name or its value.
- **Newest tools:** cargo-deny 0.22.3 and cargo-llvm-cov 0.9.3; mutest's nightly is
  nightly-2026-12-06, as the fork's newest commit builds with; the VS Code extension takes
  vscode-languageclient 12 and needs VS Code 1.91 or newer.

## [0.25.0] - 2026-12-05

- **`chock lsp --with rust-analyzer` runs both servers as one.** An editor that starts one server
  per language gets rust-analyzer's messages and chock's copies together.
- **A push of a tag on a pushed commit runs no gate.** The pre-push hook reads what git pushes;
  when the remote holds each commit already, nothing is new to judge.
- **A partial commit carries the passes it can.** `workflows` and `toolchain` name the files they
  read, so a commit that leaves out other work still carries their passes to another clone.
- **corbin's run, fixed:** a build of one package takes only its own features (`doc`, `binsize`,
  `miri`); `miri` and `unused-deep` start the nightly that the project pins; `msrv` drops the
  flags only a nightly takes; `test` runs the suite itself when the coverage build ran no test;
  debt that moves to another file or package trips a gate and is no re-key (`sort` keys by
  package). `unreferenced` runs where a nested workspace's own index answers for a member that
  the outer one names.
- **miri names the test it stopped in** from its backtrace, where libtest's own line for the test
  was still in a buffer.
- **CI runs a job again once** when GitHub could not give it a runner, and only then.
- **`chock copies` reads C# verbatim strings right.** `@""""` is a text of one quote, and `@"…"`
  runs over lines. Before, the code after such a text had no tokens, so its copies were not found.
- **A file that is not UTF-8 is read.** A Latin-1 byte reads as U+FFFD, and the lines stay where
  they are. Only a file with a zero byte is left out as not text.
- **A copy inside one wide place is reported.** A group no longer counts as a part of a larger one
  when two of its places are in one place of the larger group, which does not say that copy. On a
  judged set of 1502 copies in 37 repositories, the three fixes take `chock copies` from 1423 to
  1441 found.
- **`chock copies` finds more and reports fewer wrong places.** A group shows the part that all its
  places share. A text or a number that changes the same way twice counts as a rename. A wide pair
  that a group drops makes a group of its own, and the cut between two copies side by side falls
  where they agree least. An F# `#nowarn` line counts as an import. A window in a crowd meets only
  windows with the same text, so an edit in one file no longer changes the copies of another. On
  the judged set: 1441 to 1453 found, and 4 to 1 of 117 judged non-copies reported.
- **A one-line attribute that skips a test is no copy.** `#[ignore]` and
  `#[cfg_attr(miri, ignore = "why")]` say how a test runs, as an import says what a file needs.
  A skip that runs over several lines is a condition, and it still counts. The judged set gives
  the same answer: 1453 found, 1 of 117 non-copies reported.

- **chock builds `syn` and `proc-macro2` once.** With Cargo resolver 1 the macros share them with
  chock, and both build for size: the Linux binary goes from 5.23 MB to 4.97 MB.
- **Windows:** a tool that chock kills exits 1 and reads as killed, and `citations` matches a cited
  path by its parts, not by a `/` in the text.
- **`dead` counts `#[panic_handler]` and `#[alloc_error_handler]` as entry points.**
- **`wrappers` leaves a tree that does not exist as it is.** It made the directory for its call
  graph under any root, so a root that did not exist came into being.
- **CI keeps the gates' own output when a job fails.**
- **chock's own code is cleaner.** Since 0.24.0: copied lines 15287 to 494, `codeslop` 1212 to 0,
  `clone-abuse` 62 to 0, `duplicates` 45 to 2 lines, `splits` 8 to 0, `boundaries` 7 to 0,
  `padding`, `scan`, `nesting`, `assertions` and `crap` to 0, and `dupdeps` 4 to 0. Gates are
  declared with `Gate::new`. The copies left are mostly gate declarations and the heads of syntax
  visitors; a fold of these needs a macro that hides calls.

## [0.24.0] - 2026-12-03

- **`chock lsp` warns while you type.** The editor sends the whole text of a file at each change,
  and chock finds the copies of that text, not of the file on the disk. The server reads the tree
  once and again after each save, so an answer takes about 70 ms on a tree of 108,000 lines. An
  action opens each other place of a copy. A lens above each copy says how many places say it, and
  opens the next one.
- **Plugins for VS Code and JetBrains IDEs.** `editors/vscode` and `editors/jetbrains` start
  `chock lsp` for the open folder, so the editor shows copies while you type. CI runs each one in
  a real editor. Each release carries `chock-<version>.vsix` and `chock-jetbrains-<version>.zip`
  to install.

## [0.23.0] - 2026-12-02

- **Each gate runs at the steps you name.** `chock stage fmt commit,ci` runs `fmt` at each commit
  and in CI, but not again at the push. `chock stage typos commit --only` runs it at the commit
  alone. One word still names the first step, so `chock stage lint ci` keeps its meaning. The config
  holds a word or a list, and `chock gates` shows the steps of each gate.
- **A push runs the suite once.** Where `test` and `coverage` both run with chock's own commands,
  the coverage run gives the `test` verdict too. `commands-build`, `idempotent`, `msrv` and
  `unused-deep` build or run a second time, so they start at `ci` now. **On upgrade:** a project
  that wants one of them at the push runs `chock stage <gate> push`.
- **A push runs the suite only for the packages that the change reaches:** each member with a
  changed file, and each member that depends on one. `coverage` and `crap` judge only their files.
  A change to the lock, the toolchain, cargo's config, chock's config or a file that no member holds
  runs every package, and CI always runs every package.
- **Kept verdicts reach every worktree and every clone.** The store is in the git directory now, so
  the worktrees of one clone share it. The pre-commit hook commits the passes it holds to
  `.chock/cache.jsonl`, and another clone with the same files recalls them. On chock itself, 34 of
  43 commit gates answered at once, and the run took 2 s, not 9 s. CI never reads the file. **On
  upgrade:** the old verdict file in `.chock` is not read; `chock cache clear` removes it.

- **`chock copies` finds the code that a tree says twice, in ten languages.** It reads C and C++,
  C#, Dart, F#, Go, JavaScript, TypeScript, PHP, Python and Rust with no parser. Each group of
  places that say the same comes with a plan: what stays, which values become parameters, and
  which blocks differ. The group that removes the most lines comes first. `--html FILE` writes one
  page with the places side by side, `--since REV` keeps the copies in changed lines, `--like`
  lists what is like some lines or a draft on stdin, and `--compare` shows what two places have in
  common. A renamed or an edited copy must say at least 6 different names, numbers or texts alike,
  so two lists with the same shape are no copy. [docs/copies.md](docs/copies.md) has the rule.
- **The opt-in `copies` gate counts copied lines of code per file** and trips when a file gains
  one. On 1,619 pairs of places that people judged, chock finds 1,392 of 1,502 copies and reports
  none of the 117 pairs that are no copy.
- **`chock mcp` and `chock lsp` give the same answers to an agent and to an editor.** `mcp` is an
  MCP server with four tools; `lsp` gives a diagnostic for each copied place of an open file, with
  its other places.
- **The pinned tools are the newest:** Rust 1.100.1, cargo-binstall 1.29.0, cargo-nextest 0.9.152,
  cargo-llvm-cov 0.9.2, cargo-crap 0.10.0, cargo-deny 0.22.2, cargo-sort 2.1.5, cargo-machete
  0.10.1 and typos 1.53.0. cargo-deny comes from crates.io again: its fix for a dependency cycle
  shipped in 0.21.0, so chock no longer compiles a fork. The CI actions are the newest too.
  **On upgrade:** run `chock init --global`. The newer typos knows more misspellings, so `typos` can
  find a word that passed before.
- **`duplicates`, `padding` and `boundaries` count code that Outpost cannot place.** They read only
  the production rows of `outpost check`, so a copy in a file behind `#[cfg(windows)]`, or in a
  whole tree that Outpost could not place, counted as none and the gate passed. Such a line now
  counts as shipped. `duplicates` also counts a group with copies in production and in tests, unless
  fewer than 2 of its copies can ship. **On upgrade:** a tree with such code can trip, and the new
  rows are real copies: merge them, or record them.
- **`unreferenced` and `wrappers` stop where Outpost could not read a Rust file.** A part of the
  callers was absent, so their count of 0 proved nothing. The gate now exits 2 with Outpost's reason.
  `unreferenced` no longer stops on a small tree because Outpost printed no `unknown_callers` row.
- **`duplication` tells small functions that one `impl` copies from another.** Each function was
  too small to compare, so the copy was not seen. It is a candidate, which never trips the gate. On
  81 known copies in one open-source crate, the gate found 5 and now finds 30.
- **`lean` tells constants that repeat.** One name with two values, one name declared twice with
  the same value, and a text written out where a constant holds it are candidates.
- **The time that cargo waits for another run's lock is not the tool's time.** A build that waited
  for a lock had only the rest of `CHOCK_TIMEOUT`, so a long wait stopped a good run. The wait now
  has the same limit as the run, and the run gets its whole limit after it.
- **A failed test of chock leaves no directory in `target/test-scratch`,** and a run removes what
  a killed run left there more than a day ago. Set `CHOCK_KEEP_SCRATCH=1` to keep a failed test's.
- `saphyr-parser` is 0.4.1, `syn` is 3.0.10 and `rustix` is 1.1.6.

## [0.22.3] - 2026-11-29

- **`mutest` runs a workspace with more than 128 test binaries.** mutest writes one progress
  journal for each test binary, and chock gave up at the 129th: "too many mutation progress
  files". The limit now counts only the journals still open; a journal with its terminal row read
  frees its place and its file handle, and a byte written after that row still stops the run.

## [0.22.2] - 2026-11-26

- **`dead` takes each method of a proofhouse `#[design]` block as reached,** as it takes a
  `#[pymethods]` block: the checker runs each `#[action]`, `#[invariant]` and `#[reach]`.
- **A config that names a gate 0.21.0 removed runs.** `laws`, `links`, `proof`, `tla` and `verus`
  are no typo: a run skips them with a note, and `chock init --local` drops them from the config
  and says so. Before, `links` was refused as a typo of `lines`, so every hook stopped.

## [0.22.1] - 2026-11-25

- **`chock run mutest --mutest-partition=K/N` mutates one part of the crate.** The files split
  into N parts of about the same number of lines, each file in exactly one part, and a part keeps
  the record of every file outside it. CI runs `mutest` as 4 parts on each OS at once.
- **A gate that runs the project's tests judges a failure again.** `test`, `idempotent`,
  `coverage`, `crap`, `miri` and `mutest` still recall a pass, but run again after a failure,
  which an environment variable may have caused.
- **`--package` keeps only the features that package accepts.** A workspace run keeps every
  feature.
- **A timeout names `CHOCK_TIMEOUT`,** the variable that raises the limit.
- **`test` and `coverage` show up to 40 lines under each `FAILED` test.**
- **`testlint` reads more test code as tests.** `#[should_panic(expected = "...")]` counts as an
  assertion, and a bare `#[should_panic]` does not. A module under `#[cfg(test)] mod x;` and a
  file that opens with `#![cfg(test)]` are test code.
- **`scan` leaves out findings in inline test modules and in test-only files.**
- **`#[tokio::test]` marks a test** for `clone-abuse`, `blocking-async` and `assertions`.
- **`blocking-async` no longer flags an awaited call,** or a name imported from outside `std`,
  such as `tokio::fs`.
- **`dead` and `unreferenced` take `#[unsafe(no_mangle)]` and `#[unsafe(export_name)]` as entry
  points,** and a helper that only such an export calls as live.
- **A `target` directory under `src` is a module, not cargo output,** for `modcheck` and every
  walk of the tree.
- **`chock explain` lists every place of a finding.** `codeslop`, `scan`, `clone-abuse` and
  `blocking-async` no longer stop at 20; `codeslop` lists the places in changed files first. A
  run's own output still shows 20 and counts the rest.
- **A bare `--miri-partition` says it names nothing,** as `--package` does.
- **Dependencies:** saphyr-parser 0.4.0, errno 0.3.15; `quote` 1.0.47, which `syn` already
  builds, is now a direct dependency.

## [0.22.0] - 2026-11-13

- **Raises the minimum Rust to 1.100.0.** `rust-toolchain.toml` and `rust-version` both move to
  1.100.0; the new clippy lints that toolchain carries needed fixing across the tree.
- **Adopts `cargo::unused_dependencies` and `min-publish-age` from 1.100.0.** `Cargo.toml` turns on
  the new `[lints.cargo]` lint; `.cargo/config.toml` sets `global-min-publish-age = "3 days"`, so a
  dependency version published in the last three days is skipped while resolving.
- **Moves `strip_prefix(...).unwrap_or(...)` call sites to 1.100.0's `trim_prefix`/`trim_suffix`.**
  Internal only; no behaviour change.

## [0.21.0] - 2026-11-12

- **Two new gates, on by default: `clone-abuse` and `blocking-async`.** `clone-abuse` trips when
  one more `.clone()` is chained on another, or made on every pass through a loop. `blocking-async`
  trips when one more blocking `std::fs`, `std::thread::sleep` or `std::net` call runs inside an
  `async fn`. chock now checks a Rust project with 74 gates, 43 of them on by default.
- **Removes the `proof`, `tla` and `verus` gates, and `links` and `laws` with them.** Kani, TLA+
  and Verus proofs move to a separate tool, `proofhouse`, gate by gate. `admits` still counts an
  unaudited escape, such as `kani::assume` or a bare `ASSUME`, in whatever proof tooling a project
  keeps using on its own code.

## [0.20.2] - 2026-11-02

- **A scratch directory is removed only by an absolute path.** A mutant that emptied a project's
  root made the path relative, so a test removed the scratch of a gate running beside it.
- **The memory rule counts a cgroup's file cache as free.** The kernel reclaims `inactive_file`
  before it runs out, so a slot that read many files no longer stops `mutest` with 25 MB free.
- **`codeslop` measures a large workspace.** chock keeps only the fields of clippy's output that it
  counts, so a repository whose full output passed the 16 MiB cap no longer reports `cannot_run`.
- **`history` runs in a git worktree.** It finds the main checkout through `--git-common-dir` and
  reads the Outpost repository there. Before, a worktree reported `no .outpost repository here`.
- **`miri` builds only the targets that hold tests.** It runs `--tests`, so an example with
  `crate-type = ["cdylib"]` no longer stops the run. A crate type that Miri cannot build, a
  crash of Miri itself (an internal compiler error) and an unsupported operation report
  `cannot_run` with the reason and the test it stopped in. A crash is not undefined behaviour to fix.
- **A `mutest` run that measured nothing names the harness that did not build.** chock reads
  `failed_builds` from mutest's `summary.json` into the reason.
- **A gate name that this chock does not know is skipped with a note.** A config written by a
  newer chock no longer stops an older one. A name near a gate's name is a typo, and chock still
  refuses it and names the gate you meant.
- **A verdict that changed names a chock version change.** For example: `…; chock went from 0.20.1
  to 0.20.2 since then`.
- **A recalled verdict holds Outpost's head too.** A gate that reads the commits was recalled stale
  where Outpost's history moved and git's did not.

## [0.20.1] - 2026-11-02

- **No project pins chock.** CI installs the newest chock, so a pin held CI on an older one.
  `chock init --local` no longer writes `CHOCK_VERSION` into `tool-versions.env`. It removes the
  line, and its comment, that an older chock wrote, and it says so. It moves the other pins and
  keeps the project's own keys as before.
- **A pin file that names no chock is moved in place.** It shares a pin with chock's, so `init`
  updates it. Before, `init` wrote a `tool-versions.env.chock` copy beside it.

## [0.20.0] - 2026-11-01

- **A hook names the chock that ran it, and the gates that the next stage adds.** After the
  pre-commit hook: `chock 0.20.0 at <path> judged the commit's 33 gates; the push adds 9: binsize,
  coverage, crap, …`. A pass at the commit no longer reads as a pass at the push. The path shows an
  older chock earlier on the hook's `PATH`.
- **A gate whose verdict changed since the last run says what changed.** For example: `chock:
  testlint was ok 4 min ago and is TRIPPED now; changed since then: src/a.rs`. Where no file
  changed, the line says so, since then a tool, the config, the record or git changed the verdict.
- **A recalled verdict says `recalled`.** The progress line said `ok after 0 s`, which read as a
  gate that judged the tree again.
- **The report does not print a tripped gate's findings a second time.** When stdout and stderr
  reach one terminal, file or pipe, as in a git hook, the progress line showed them already. The
  table keeps the gate's row. When the two streams go apart, each stream keeps the findings.
- **In a hook, a passing gate counts its advisories in one line.** For example: ``2 findings not
  shown in a hook, since this gate passed: `chock explain profile` lists each one``. `lean` counts
  its candidates the same way. `chock run` still lists each advisory.
- **`codeslop` finds minified code and short names.** The gate also counts `chock::long_literal`,
  a string literal of more than 300 characters on one line, and `chock::short_name`, a binding of
  one or two characters that the code reads more than 5 lines below it. It also warns on five
  clippy restriction lints, among them `indexing_slicing` and `arithmetic_side_effects`. A record
  that an older chock wrote takes a first record of each new measure from a local run, and does
  not fail. CI writes no record, so there a new measure fails until a local run records it.
- **The lint floor also holds `panic_in_result_fn` and `as_conversions`.** Both are clippy
  restriction lints, so only a lint table turns them on. A project with `"lint_floor": true` fails
  `profile` after the upgrade until its lint table names both.
- **`profile` advises when `[profile.release]` does not set `overflow-checks`.** Release builds
  then wrap on integer overflow silently. The advisory never fails the gate; `false` still fails.
- **chock meets its own lint floor.** chock's `Cargo.toml` holds the whole floor, and `clippy.toml`
  allows `unwrap`, `expect`, `panic` and printing in tests only.
- **`mutest` keeps the tests that killed each mutation.** Each run writes
  `.chock/mutest-kills.json`: each evaluated mutation with its function, its verdict, the tests
  that killed it (with `mutest_exhaustive`) and a hash of the function's body. Git ignores the
  file, and `chock init` adds the ignore line.
- **`admits` keeps a Rust escape that a test covers.** A `// checked: <crate> <test>` comment right
  above a Rust escape keeps it, when that workspace crate defines that test. An escape that still
  counts says why.
- **A record that the pre-commit hook writes goes into the commit of `git commit --only`.** With
  `--only`, git gives the hook a separate index. The baseline record and the crap record now go
  into that index too, so the commit holds them.
- **`links` can limit a link to one file.** Write `<file> <Type::fn>`. A link never names an item
  of the model that holds the link.
- **`splits` never moves the item that a module is named for.** A file's kept lines count only
  its items.
- **`testlint` counts a call with a turbofish.** A test helper called as `twin::<M>(x)` is a call.
- **`hazards` leaves out the lens `hazard_long_comment_block`.** The `slop` gate owns comment
  length. chock ignores a record row for the lens, and drops it at the next write.
- **`measures` judges again when HEAD or its upstream moves.**
- **`doc` passes `--keep-going`.** cargo otherwise stops at the first package that fails and hides
  the rest.
- **A `commands` entry can name `cannot_run_codes`.** For such an exit code the gate says
  `CANNOT RUN`. Any other non-zero code still fails the gate.
- **`unused` and `unused-deep` count a dependency that only turns on features as used.**
- **`proof` reads `metadata.kani` only from the root manifest.** It notes each member table that
  Kani skips.
- **The publish workflow is safe to run twice for the same tag.**

## [0.19.0] - 2026-10-27

- **On a CI runner, only `CHOCK_MEMORY` stops a tool for its memory.** With no limit set, chock
  stopped a tool whose processes held more than half of all memory while less than a tenth stayed
  free. A CI runner serves one job, and on a 16 GB runner the rule stopped `mutest` at 13,576 MB.
  Now, where the `CI` variable is set and is not empty, `0` or `false`, only a `CHOCK_MEMORY`
  limit stops a tool. Elsewhere the rule stays.
- **A ratchet gate finds its tool in the project's pinned downloads.** A gate that keeps a record
  looked for each tool it reads on `PATH` only, so after `chock init --downloads` the `verus` gate
  said CANNOT RUN. Now a fetched download that the project pins, such as `VERUS`, counts.
- **`chock init --downloads` fetches tlapm again.** The tlaplus team rebuilt tlapm 1.6.0-pre on
  2026-10-28 with new files, so the pinned SHA-256 no longer matched and the install failed. The
  `TLAPM` pin now names unchanged copies of the 1.6.0-pre files of 2026-10-29, which chock keeps
  on its release `tlapm-1.6.0-pre-2026-10-29` with the notices of the provers inside them.
- **A `deps` finding on `Cargo.lock` gives the real line of its crate.** cargo-deny numbers the
  lines of a list of crates that it makes, and prints that number beside the path of
  `Cargo.lock`. chock copied the number, so `Cargo.lock:21` for a duplicate `base64` showed
  another crate. Now the finding gives the line `name = "base64"` of the version that cargo-deny
  named, or no line where `Cargo.lock` has no such entry.
- **`init --local` never lowers a tool pin.** Where a project's `tool-versions.env` holds a newer
  version than this chock's pin, such as `CARGO_BINSTALL_VERSION=1.26.1` against `1.26.0`, the
  project's version stays, and `init` prints `kept CARGO_BINSTALL_VERSION=1.26.1, newer than this
  chock's 1.26.0`. Before, `init` wrote chock's older version over it.
- **`links` counts a link to a file outside the project.** A `code:` link such as
  `../other/src/lib.rs::f` is a stale link with the key `outside`. Before, its path went into the
  record's key, and the whole gate stopped with CANNOT RUN.
- **`profile` holds each lint table to a lint floor.** Each effective `[lints]` table, or the
  root's `[workspace.lints]` that members inherit, sets a fixed set of rustc and clippy lints to
  `warn`, `deny` or `forbid`, among them `missing_docs`, `unwrap_used` and the `all` and
  `pedantic` groups. The gap for `unwrap_used` names `allow-unwrap-in-tests = true` in
  `clippy.toml`, which keeps it out of tests. The root `clippy.toml` sets `max-fn-params-bools = 0`. Each gap is a
  finding at the table header, such as `add unwrap_used = "deny" under [lints.clippy]`. The new
  `lint_floor` key decides what a gap does: absent, it is an advisory and the gate still passes;
  `true` fails the gate; `false` does not check the floor. `chock init --local` writes
  `"lint_floor": true` when it creates a config, and leaves a config that a project has alone. A
  project that upgrades sees advisories only. docs/gates.md lists each floor lint and what it
  keeps out.
- **`slop` allows the doc sections that the floor asks for.** A `/// # Errors`, `/// # Panics`
  or `/// # Safety` line ends a comment block and is not counted. A summary of two lines and each
  section of two lines then pass, so `missing_errors_doc` and `slop` no longer conflict.
- **`verus` records the functions each proof file verifies.** Verus now reports each run as JSON,
  and the gate keeps one row for each function of a proof file's crate, such as
  `proofs/verus/jobs.rs#shares`. A run that no longer verifies a recorded function trips the gate,
  so a deleted or renamed proof no longer passes quietly. `chock baseline verus` writes a new list.
  The first run writes the record. A mutant's run adds no row, and a file that does not verify trips
  the gate whatever the record holds.
- **A stopped command takes every process under it.** When chock stops a command at its deadline
  or at the memory limit, it first stops each process under the command, then kills them all.
  Before, chock killed only the command's process group, so a process in a group of its own lived
  on: mutest starts each test so, and the test of a looping mutant ran for hours after the gate
  ended. The walk reads `/proc`, so it runs on Linux; elsewhere the group kill stays.
- **chock reads the Rust release each crate promises.** It takes `rust-version` from `cargo
  metadata`, with an inherited value too, and asks no crate for code its release cannot build.
  Below Rust 1.81, `profile` notes that clippy skips `allow_attributes` and
  `allow_attributes_without_reason`, and `source` and `chock edited` take a `//` comment on the
  line above an `#[allow]`, or after it on its line, as its reason. docs/gates.md has a new
  section, "Rust versions", with each feature, the release that brought it, and what chock does.
- **`hygiene` finds more ways into a repository.** It names a character that no reader sees in
  any tracked file outside tests: a Unicode tag character, two different variation selectors in a
  row (GlassWorm), or a bidirectional control (CVE-2021-42574). It names a `.gitmodules` value
  that holds a control character or begins with `-` (CVE-2025-48384, CVE-2017-1000117), and a
  tracked link into `.git` (CVE-2024-32002). It knows the tokens of GitHub OAuth and apps,
  crates.io, npm and PyPI, reads `.npmrc` and `.pypirc`, and names a tracked `.git-credentials` or
  a `credentials.toml` under `.cargo`. The example key that AWS or GitHub prints in its documentation is no
  longer a finding.
- **`toolchain` refuses a toolchain at a local `path`**, which runs whatever each machine put
  there, and gives an advisory for a release before `1.96.0`, whose Cargo has a known security
  fault (CVE-2026-33056, CVE-2026-5222, CVE-2026-5223).
- **`echoes` counts a comment that only says its code line.** The new gate is on by default. A
  comment block counts when every word it says, other than filler such as `the` or `get`, stands
  in the code line under it, such as `/// The config path.` above `fn config_path()`. A tag such
  as `SAFETY:` or `TODO`, a heading or a code fence keeps a block out. The record holds a count
  per file, so only a new echo trips. The `missing_docs` floor of `profile` asks for a doc on each
  public item, and `echoes` keeps that doc from only repeating the name.
- **`wrappers` counts a function that is one call and has one caller.** The new gate is opt-in and
  needs `outpost`. It reads `outpost graph export` and counts the lines of each private function
  whose body only passes names, fields or borrows to one call, and whose one caller is in its file
  and is no test. A wrapper that is `pub`, has its caller in another file, or that the tree names
  again is a note that says which. docs/gates.md holds the rule whole.
- **`unreferenced` counts what Outpost is sure nothing calls.** Before, chock kept back a dead
  function when its name stood anywhere else in the tree, such as in a test or a string, so a
  common name hid dead code. Now Outpost's `unknown_callers` sets apart the code whose callers it
  cannot know, and chock counts the rest. A record can rise where the old rule hid dead code. An
  Outpost that does not print `unknown_callers` stops the gate with `update outpost`.
- **`scan` leaves out the files only tests build.** A finding under a `tests` directory, such as a
  crate's integration tests, or in a file such as `parse_tests.rs` or a module's `tests.rs`, no
  longer counts. Before, `unwrap-in-production` fired on integration tests and on unit test files.
- **A gate refuses an Outpost answer longer than chock keeps.** chock keeps 16 MiB of a command's
  output. A larger answer now stops the gate with `outpost printed more than chock keeps`, not a
  parse error on half an answer. `wrappers` reads the call graph through a file in
  `target/test-scratch/chock`, so it has no cap.
- **A new build of chock judges the tree again.** A kept verdict was keyed on chock's version
  only. So a build from the main branch, at the same version as an older build, answered with the
  older build's verdicts. Now the key holds the size and mtime of chock's own binary too, as it
  does for every other tool.
- **A mutant hunk that moved applies only where it is sure.** A hunk of a `proof` or `verus`
  mutant applies at its line. When the code moved, it applies at the one place where its old lines
  match. Before, it applied at the nearest match, so a line that the file holds twice could take
  the fault in the wrong function. Now such a hunk trips the gate with `make the mutant again`.
  A later hunk of the same patch moves as far as the hunk before it.
- **`chock edited` passes over a file that is not text.** Before, a font or an image among the
  named paths stopped the command with `stream did not contain valid UTF-8`, and no other file
  was checked. Now chock skips such a file, as the gates do, and checks the text files.

## [0.18.0] - 2026-10-26

- **`mutest_proofs` lets a Kani proof kill a mutation.** With `"mutest_proofs": true`, `mutest`
  tries each mutation that no test detects against the Kani harnesses of its file, and against
  those that check the contracts of its functions. A harness that verifies on the file as it is,
  and fails on the mutation, kills it. The report names the harness of each kill, and one lead sums
  up what the tests and the proofs killed. Kani runs one job at a time, in a copy of the project
  under `target/test-scratch/`, so `mutest` then runs in the suite's lane. A mutation builds as in
  mutest's own build: a replaced expression keeps the old one for its type, and the crate roots get
  `extern crate alloc;` and `#![feature(allocator_api)]` where mutest's code names them.

## [0.17.0] - 2026-10-26

- **New gate `workflows`, on by default: each GitHub Actions workflow and action pins the code it
  runs.** A `uses:` must name a full 40-character commit SHA, and a container, service or
  `docker://` image must name its `sha256` digest. A tag, a branch or a short SHA trips the gate,
  because the owner of the action, or an attacker who takes the owner's account, can point it at
  new code. A path in the same repository, `./` or `$/`, passes. An image named by an expression,
  and a file that is not YAML 1.2, trip the gate, because chock cannot check their pins. The gate
  reads each `.yml` or `.yaml` file directly in `.github/workflows`, and each `action.yml` or
  `action.yaml`. It resolves YAML anchors and aliases, and each finding names the line of its
  value.
- **A project with unpinned uses keeps the gate off after the upgrade.** `wiring` asks only for a
  gate that would pass. `chock run workflows` lists each use to pin, and `chock init` switches the
  gate on when it passes.
- **Kani proves the pin rules** for each value up to 44 bytes for an action and 74 bytes for an
  image. Three mutants show that the proofs catch a short SHA, a digest without `sha256:`, and a
  local path that does not start with `./` or `$/`.
- **chock pins its own 28 uses** to the commit of each release tag, with the tag in a comment.
- **The gate reads YAML with `saphyr-parser` 0.2.** A file that makes more than 100000 nodes once
  its aliases are copied trips the gate, so a few nested aliases cannot fill the memory.
  `cackle.toml` grants the new crates only what they use: unsafe code to `arraydeque`, file and
  process access to the build script of `thiserror`, and a proc macro to `thiserror-impl`.

## [0.16.2] - 2026-10-25

- **A Kani error that stops a run gives its place.** Kani writes the compiler's error to stdout,
  and stderr holds only cargo's summary, so the `proof` gate said "could not compile". The gate now
  reads the first marked error from stderr, then from stdout, with the `-->` place under it, as in
  `error[E0308]: mismatched types at src/lib.rs:13:25`. The failure details of every tool give the
  place too.
- **The Kani listing turns on each unstable feature the manifest turns on.** A crate that turns on
  a feature in `[package.metadata.kani.unstable]` or the workspace's table could not list a
  contract's harness, since `cargo kani list` reads neither table. The listing now passes
  `-Z <feature>` for each one.
- **The `verus` gate passes a proof file only when Verus verified a function and exited 0.** A file
  with no function in `verus!` gave `0 verified, 0 errors` and passed, so it proved nothing. Such a
  run, and a run that exits nonzero after a clean results line, now give no verdict: a proof file
  trips, and a mutant refutes nothing.
- **A failed mutest run keeps mutest's stderr.** The gate writes it to `stderr.txt` in the retained
  results directory and names that path in the finding, since the finding quotes only the tail.
- **A spawn keeps a lower cargo job cap that its caller sets.** Each spawn set `CARGO_BUILD_JOBS`
  after the caller's own value, so the caller could not lower it. The mutest gate now plans its
  driver at 3072 MB a job: on a large workspace, 11 jobs peaked near 2.1 GB each.
- **`modcheck` reads the modules a file's own `macro_rules!` declares.** A call such as
  `shapes! { circle "Circle", square "Square", }` to a macro with `$($m:ident $label:literal,)*`
  and `$(pub mod $m;)*` declares `circle` and `square`, but modcheck reported their files as
  orphans. It now matches each call against the arms of a `macro_rules!` earlier in the same file,
  and each identifier the first matching arm binds to a `mod $m;` variable declares a module. An
  arm with a fragment such as `expr` stops the search, so modcheck guesses nothing it cannot read.
  A macro from another file or crate is not read.

## [0.16.1] - 2026-10-23

- **`chock doctor` counts a download pin as a pin.** A tool fetched from its URL, such as Verus
  with `VERUS_VERSION`, `VERUS_URL` and `VERUS_SHA256`, got the row "BROKEN verus switched on and
  run by verus, but tool-versions.env does not pin it" beside its ok row. The check read only the
  crate pins. It now reads the download pins too.

## [0.16.0] - 2026-10-23

- **`tla.engines` lets Apalache alone check a model, with no TLC run.** With
  `{"Spec": ["apalache"]}`, the inductive proof judges `Spec.cfg`, and one bounded Apalache run must
  find each other cfg violated. Apalache names only the first invariant that a run violates, so the
  gate runs each invariant that no variant named alone, on each variant that checks it. The gate
  refuses Apalache alone for a model with no inductive invariant, and for a cfg with a `PROPERTY`,
  a deadlock check, or a verdict that Apalache cannot show. A model that `tla.engines` leaves out
  keeps TLC and Apalache, so a project without the setting sees no change.

## [0.15.0] - 2026-10-23

- **`admits` counts every proof step that nothing checks, not only Lean's.** It counts
  `kani::assume` in any Rust file, the Verus escapes as before, and a TLA+ `ASSUME`, `ASSUMPTION`
  or `AXIOM` that names no constant of its module. A project with such a line trips the gate
  after the upgrade. List each step that stays in `.chock/escapes.json` with its reason, or run
  `chock baseline admits`. An entry that keeps no step trips the gate.
- **The new opt-in `laws` gate pins the text of each law.** A law is a TLA+ theorem with the
  definitions it reaches, a Verus `requires` or `ensures` with the spec functions it reaches, or a
  Kani harness's attributes and checks. Each is keyed by its file, its name and the hash of its
  text, so a weaker law trips the gate until `chock baseline laws` records it.
- **`proof.require_cover`** makes a Kani harness with no `kani::cover!` trip the `proof` gate.
- **chock keeps its 13 `kani::assume` lines** in `.chock/escapes.json`, each with its reason,
  and turns `laws` on for its 6 TLA+ theorems, 6 Verus contracts and 5 Kani harnesses.
- **The README and docs/gates.md name the proof tools** and say what each proof gate checks.

## [0.14.0] - 2026-10-21

- **chock runs every gate on itself but `shellcheck`,** which has no shell script to read. Five
  more gates are on: `lines`, `seams`, `owners`, `calls` and `verus`. `seams` keeps `syn` and
  `proc_macro2` in the gates and the token reader, and `std::process::Command` in `exec`, `init`
  and the oracle's sandbox. `owners` keeps each environment variable in one reader, so `PATH`
  and `JAVA_HOME` each have one now. `calls` wants a write before each `std::fs::rename`.
- **chock proves its job counts with Verus.** A proof file holds copies of six functions that
  plan the jobs of a run. Verus proves that each gives at least one job, and no more than the
  cores, the memory or the person allow. Each of its 8 mutants breaks one function, and Verus
  must fail on it. (Removed in 0.21.0, with the rest of the Verus, Kani and TLA+ gates.)
- **`chock init --downloads` installs the Rust toolchain that the pinned Verus names.** The new
  `VERUS_SETUP` line runs `rustup toolchain install 1.99.1 --profile minimal`, so the `verus`
  gate runs in a new CI job too.
- **A test checks each gate count in README.md and docs/gates.md** against the registry and
  chock's own config.
- **The pre-commit hook names what a commit leaves out.** Such a commit lowers no record, so CI
  then fails each record above what the commit holds. The hook said only "changes or files"; now
  it names them and says that CI fails. `chock baseline` names each change that it counted but
  that is not staged, because CI measures the commit and not the work tree.

## [0.13.0] - 2026-10-21

- **`chock run tla --model=NAME,...`** checks only the cfgs of the named models, and proves only
  the theorems of their modules. A name with no cfg and no theorem is an error.
- **`tla.smt_encoding`** sets the SMT encoding of Apalache for each model, such as
  `{"OpHeads": "arrays"}`: `oopsla19`, `arrays` or `funArrays`. The `tla` gate refuses another
  name.
- **chock proves its own models with TLAPS.** `RunLock.tla` and `BaselineWrite.tla` state that
  `IndInv` holds at `Init`, that each step of `Next` keeps it, and that it gives `Safe`, for any
  number of runs and of crashes. tlapm proves all 45 obligations.
- **chock pins tlapm.** `tool-versions.env` pins `TLAPM` 1.6.0-pre for Linux x86_64 and macOS
  arm64. On a machine the pin has no file for, such as Windows, `tla` gives a note and proves no
  theorem, where before it could not run.
- **Kani mutants in `proof`.** A patch in `proof.mutants`, `proofs/kani/mutants` when left out,
  puts a fault in one file and names the harness that must fail on it. chock runs that harness on
  a copy of the project that holds the fault. A mutant that verifies, that stops Kani before it
  checks the harness, or that names a harness Kani does not list trips the gate. chock's own
  mutant makes the size bound of `duplication` too small, and its harness must fail.
- **TLAPS runs.** 0.12.0 gave tlapm a cache directory whose parent did not exist, so tlapm stopped
  on each module that states a theorem. The gate now makes that parent. Where tlapm stops, the
  gate gives tlapm's own error line.
- **A smaller binary.** A `collect` into a `BTreeMap` adds its own copy of the sort code, so
  chock builds such maps by insert. The release binary is 4,323,632 bytes, 26 KB smaller than
  0.12.0.
- **The configuration doc names `miri.packages`, `miri.exclude` and `miri.flags`,** and the
  default flags that `flags` replaces.
- **Newer tools.** cargo-binstall 1.26.0, cargo-nextest 0.9.149, cargo-crap 0.9.0 and Verus
  0.2026.10.18.7d82994.

## [0.12.0] - 2026-10-21

- **A profile the merge cannot read no longer stops `coverage` and `crap`.** chock runs the
  coverage command with `-failure-mode=all` added to `LLVM_PROFDATA_FLAGS`, so llvm-profdata leaves
  a cut-short `.profraw` out and merges the rest. Each gate then gives CANNOT RUN, names each
  profile left out, and still shows what the rest count. No record is written from such a run. A
  failure mode the project sets itself stays.
- **TLAPS in the `tla` gate.** tlapm proves each module under `tla.dirs` that states a theorem.
  The gate trips on an obligation that no backend proves, on an `OMITTED` proof, and on a step
  with no proof, and names the file and the line of each. The project pins tlapm as `TLAPM` in
  `tool-versions.env`, and `chock init --downloads` fetches it; without the pin, the gate gives a
  note. `tla.timeout_s`, `tla.timeouts` and `tla.workers` apply to tlapm too.
- **Each suite run keeps its whole output.** `target/test-scratch/chock/test.txt` and
  `idempotent.txt` now hold the output of every run, under a line that counts the tests that
  passed, failed and were ignored. A run that chock stops at its memory limit or its deadline
  keeps what it printed too, and its CANNOT RUN reason gives the count and names the file.
- **`proof` keeps a row for each Kani harness.** A harness that leaves the code trips the gate
  until `chock baseline proof` records the change, as `pinned` does for a pin. A harness that fails
  still trips the gate whatever the record holds, and chock records nothing from that run. The gate
  now needs a record: a local `chock run proof` writes the first one, and CI cannot run the gate
  until that record is committed.
- **The `proof` config section.** `proof.packages` names the packages Kani lists and verifies, each
  passed as `-p`; the whole workspace when left out. `proof.timeout_s` limits the verification run;
  chock's tool limit, 1800 s or `CHOCK_TIMEOUT`, when left out. A run past the limit trips the gate
  and names `proof.timeout_s`, where it said before that chock gave up waiting for cargo.

## [0.11.1] - 2026-10-20

- **chock reads the tree of a newer Outpost.** A newer Outpost prints `outpost tree --json` as a
  list of entries, each with its path from the root, where an older one nested each directory's
  entries under it. In a project whose config names `"vcs": "outpost"`, `hygiene`, `shellcheck`,
  `lines` and the edit hook said `outpost printed a tree chock cannot read: invalid type: map,
  expected a sequence`, so the pre-commit hook refused every commit. chock now reads both shapes.
- **chock no longer passes `--grouping=report` to `outpost check`.** Outpost reports the grouping
  measures by default from 2026-10-18, and a later Outpost drops the option. An older Outpost
  withholds them below its modularity floor, so `boundaries` and `measures` see fewer rows there.

## [0.11.0] - 2026-10-19

- **A short report for a run that names no gate.** `chock run`, `--fast`, `--ci` and the hooks give
  a line only to each gate that tripped or could not run, and the last line counts the rest. A
  clean `chock run --fast` now prints one line, such as `45 gates ok.`, where it printed one line
  for each gate. A run that names its gates, `chock survey` and the new `chock run --verbose` still
  give every gate a line. An advisory keeps its block, and the JSON does not change.
- **The `pinned` gate.** A document pins a test with a code span `test:<file>#<name>`. The gate
  trips when the file no longer has that test, a test in a `proptest!` block, or a table row with
  that name in its test code. Each pin is one row of the record, so a pin that leaves the documents
  also trips the gate until `chock baseline pinned` records the change. The gate is on by default
  and reads source only.
  chock now has 68 gates: 39 are on by default, and 29 are opt-in.

## [0.10.3] - 2026-10-19

- **`links` finds the items in a `verus!` block.** A link such as `\* code: src/stat.rs::vouches`
  said that it names nothing when `vouches` was inside `verus! { … }`, because the gate skipped the
  body of each macro call. Now the items of a `verus!` block take the path of the module that holds
  the block. The body of any other macro call still holds no item that a link can name.

## [0.10.2] - 2026-10-18

- **A new item against a record of zeros trips the gate.** A ratchet that keys by item, such as
  `duplicates`, refused to run when its record held only items at zero and the tree had a new one.
  It said that the keys changed, and it told the reader to re-record. Now the gate trips and names
  the new item, because a record that owes nothing has no debt that a re-key could hide.

## [0.10.1] - 2026-10-18

- **The crates.io description counts no gates.** The 0.10.0 description said "59 gates", and
  chock has 67. The description now says what chock does, so a new gate does not make it wrong.
- **The `--json` example in the guide shows the version that prints it.** It said 0.9.0.

## [0.10.0] - 2026-10-17

- **Proofs: `tla`, `verus` and `links`.** Three opt-in gates check the specs and proofs that a
  project keeps beside its code.
  - `tla` runs TLC on each model under `proofs/tla`. `M.cfg` must pass, `M_reach.cfg` must fail,
    and each other `M_*.cfg` is a bad variant that must fail. Each invariant must fail in at least
    one bad variant. Apalache proves the inductive invariant `IndInv`: `Init` makes it true, one
    step keeps it true, and it implies each invariant. TLC 1.8 and later write a trace spec next
    to the model at each violation. chock stops this, so a run adds no file to `proofs/tla`.
  - `verus` runs Verus on each file of `proofs/verus`. Each patch in `proofs/verus/mutants` puts a
    fault in one function, and Verus must fail on it. chock patches a copy, never your file.
  - `links` holds a model or a proof to the code that it describes. A comment such as
    `\* code: src/run/lock.rs::once` names the code. The gate counts each comment that names no
    code, or names code that is not there, and the count must not go up.
- **Download pins.** `tool-versions.env` pins a tool that is no crate, such as TLC, Apalache or
  Verus, with `X_VERSION`, `X_URL` and `X_SHA256`. A pin can give one URL and hash for each
  system, such as `X_URL_x86_linux`. `chock init --downloads` fetches the download of each gate
  that is on, and holds it to its hash. `chock doctor` reports each download. A hash with no URL
  stays the project's own, unless a gate claims it.
- **Git pins.** `X_GIT` and `X_REV` install a crate from one commit of a repository. chock pins
  `cargo-deny` to the commit `07d1287` of the `outpostHQ/cargo-deny` fork, which holds a fix that
  is not in a release yet.
- **Each message names its repair.** A gate whose download is not fetched says to run
  `chock init --downloads`, and `chock enable GATE` first for a gate that is off. A pin with no
  URL gives the URL line that chock ships. `chock doctor` runs the Java that `tla` finds, and
  asks for no pin for it.
- **Miri names the test it stopped in.** When Miri cannot emulate an operation, such as a
  directory open on Windows, the `miri` message names the test that asked for it.
- **Help for each command.** `chock COMMAND --help` explains one command. A command or a gate name
  that is nearly right gets "did you mean". `chock run --skip NAME` runs every gate but that one.
- **The gate list.** chock has 67 gates: 38 are on by default, and 29 are opt-in.
  `chock gates` lists each one, with what it checks.
- **New documentation.** The README starts with a quick start and the words that chock uses. The
  guide follows the work in order, from the install to the removal, and ends with a table of
  common problems and their repairs.
- **Larger mutest runs.** A mutest run over a whole crate can write more than 64 MiB of progress.
  chock now accepts a progress file of up to 1 GiB, and still reads a file from an older mutest
  build, with its limit of 64 MiB.
- **Tools.** `cargo-crap` is 0.8.0. TLC is 1.7.4, Apalache is 0.62.4, and Verus is
  0.2026.10.04.426d8b0. The mutest fork builds with `nightly-2026-10-17`.

## [0.9.1] - 2026-10-14

- **A commit that leaves out a change in the work tree lowers no record.** The pre-commit hook
  measures the work tree. When a tracked file held a change that nobody staged, or a new file was
  not added, the hook lowered a record to that tree and put the record into the commit. CI then
  measured the commit, which did not hold that change, and could trip. Now the record waits, as it
  does outside a commit, and the hook says why. Stage the change, or stash it with
  `git stash -k -u`, to lower the record. The files that chock writes itself do not count.
- **The hook says when `.chock/baseline.json` holds a record that the commit leaves out.** When
  the commit-msg hook refused a commit, git dropped the record that the pre-commit hook had staged.
  The record stayed in the work tree, so the next try wrote nothing, staged nothing, and said
  nothing.
- **`chock init` ignores the numbered copies it writes.** When `tool-versions.env.chock` was
  taken, `init` wrote `tool-versions.env.chock.1`, and `.gitignore` did not hide that file. `init`
  now adds `?*.chock.[0-9]*` to `.gitignore`.

## [0.9.0] - 2026-10-14

- **Declared rules: `seams`, `owners` and `calls`.** Three opt-in gates hold rules of your design.
  `seams` keeps a Rust path or a crate to the files or packages you name. `owners` reports a value,
  such as an environment variable, that more than one file reads. `calls` reports a function that
  makes a call without the call it must come after or with. Each finding gives your reason.
- **`forbidden` takes `in`.** A phrase with `in` is refused only in those paths.
- **`secrets` adds your own credential shapes** to `hygiene` and `history`, by name, prefix and the
  fewest characters after it.
- **`chock edited` checks the path seams** of each edited file.
- **`chock run test --package=NAME --filter=TEXT` runs part of the suite.** The verdict answers for
  that part alone.
- **`chock baseline --moved OLD=NEW` moves a record to a renamed file**, on every system's record.
  It refuses a file that the record already holds, so no total goes up.
- **`proof_jobs` caps the Kani harnesses `proof` verifies at once**, so the proof run uses less
  memory.
- **A failed suite leaves its whole output** in `target/test-scratch/chock/test.txt`, and each
  finding names the file. `idempotent` does the same.
- **`coverage` lists the lines no test ran, file by file,** in `target/test-scratch/chock/coverage.txt`.
  Compare the list of a CI job with the list of your machine when the counts differ.
- **`test` reads `FAIL <case> <why>` lines** of a runner's own stage, where no test is named.
- **A run names the keys the next commit lowers or drops**, ten at most.
- **The hooks of `git commit -a` read the index git commits.** Before, they read the default index.
- **`codeslop` gives the file and line** of each finding.
- **`mutest` checks that the tree is the one it mutated**, reads its totals from mutest's results,
  and caps the test threads of each mutation run.
- **A test counts 512 MB of memory, not the 2 GB of a build job.** `test` and `mutest` ran one test
  at a time on a Mac with 7 GB, so `mutest` on macOS took three times as long. Now a Mac runs a test
  on each of its 3 cores.
- **A run reads the free memory once.** On Windows each read starts PowerShell, and a run read it
  two or three times, so each `chock` command took longer there.
- **No walk enters a directory that holds its own `.git`**, such as a nested repository.
- **`commits` and `chock message` judge the width of each body line**, 72 by default, and
  `message.width` sets another. A line with no space, such as a URL, is never judged.
- **`crap` does not judge a function that has no coverage**, in a file the coverage run did not
  build, such as a Kani proof or code for another target. A coverage report that names no file
  cargo-crap scored stops the gate, so nothing passes unjudged.
- **`crap` judges a function the record does not hold in its file as new.** cargo-crap paired a
  function with a removed function of that name in another file, and reported a rise.
- **`chock run mutest --mutate=FILE,...` mutates only the named files** and keeps the record for
  every other file.
- **`just setup` sets up a machine to work on chock.** `chock init --local` leaves chock's own pin
  file as it is, and writes no copy beside it.
- **`admits` passes in a tree with no `.lean` file**, so a Rust project keeps the gate on. Before,
  it could not run there.
- **A commit keeps the `lines` record.** The pre-commit hook read its key, `total`, as a deleted
  file and dropped it. A record that 0.8.0 left as `"lines": {}` is still a record: a person runs
  `chock baseline lines` once to write it again.
- **`lines` counts no line in a binary file.** A file with a NUL byte in its first 8000 bytes is
  binary, as git reads it. Before, an image counted each of its newline bytes as a line.
- **`mutest` takes a progress journal whose pid another process holds now.** The process that
  wrote the journal ended, and the system gave its pid to another process. Before, the run stopped
  with "mutation progress process identity is stale". A TLA+ model in mutest-rs found it.
- **`chock doctor` calls the editor hook silent only after an edit.** `chock init --local` marks
  when it wired the hook, so `just setup` on a new clone passes.
- **The early-return finding of `testlint` says to drop the return** when you mark the test
  `#[ignore = "why"]`.
- **A second `chock init --global` installs nothing.** A tool already at its pin is kept, and
  only its setup line runs again. Before, chock fetched every pin on each run.
- **Only one run holds a tree.** The run lock is the system's lock on `.chock/run.lock`, so the
  system lets go of it when a run exits or dies. Before, two runs could each judge a dead run's
  lock stale, and then both measured the tree. An older chock removes the file, so give every
  run in a tree the same chock.
- **A run reads the baseline after it takes the run lock.** Before, a `chock baseline` that ended
  while the run waited lost its record when the run wrote the baseline back.
- **The pins move to the newest releases:** cargo-binstall 1.25.3, cargo-nextest 0.9.148,
  cargo-crap 0.7.0 and typos-cli 1.51.1. cargo-crap 0.7.0 also scores the default methods of a
  trait, so `crap` can find a function over 30 that it could not see before.
- **The README and the docs name every 0.9.0 command and option**, and the agent contract shows
  how to run part of the suite. SECURITY.md says that `chock init --global` builds `cargo-mutest`
  from the newest commit of the fork's `main`.

## [0.8.0] - 2026-10-13

- **`test_wrapper` runs the suite under a command of yours.** Name a script that starts a service
  the tests need, such as a database. chock puts it before the `runner` command, the `coverage`
  command and `cargo mutest`.
- **`mutest_exhaustive` names the tests that detect nothing.** With `true`, mutest runs every test
  on each mutation. Each test that detects no mutation, or only mutations another test detects
  too, is a candidate.
- **`mutest_args` passes your own flags to mutest**, such as `--timings`, after chock's own. The
  results directory under `target/test-scratch/` then stays for you to read.
- **`chock doctor` passes a missing tool that only switched-off gates run.** The row says which
  gates run it.
- **The last line of a run names the gates**, such as `1 of 4 gates tripped (complexity).`
- **A run counts the candidates and does not list them.** A candidate never trips a gate, and
  `chock explain GATE` still lists each one.
- **`crap` no longer notes the functions that are not in its record.** The note came with every
  pass, and `chock baseline crap` keeps the higher score of each function.
- **A record that goes down says by how much**, such as `lowered the record for slop (9 to 4)`.
- **`duplicates` names where the other copies are**, from Outpost's duplicate groups.
- **At a commit, the hook writes a `crap` record from an older chock again in the compact layout,**
  one function to a line, with the same scores, and adds it to the commit.
- **`chock baseline crap` writes the compact layout too.** It wrote the record pretty, one field
  to a line, and the hook then wrote it compact again.
- **`lean` no longer lists a public function that only passes its parameters on.** Code in other
  modules may call it, and `lean` cannot see those calls.
- **`lean` lists two arms with the same body only where one arm is shorter.** It counts the lines
  rustfmt gives one arm with both patterns, at rustfmt's default width of 100.

## [0.7.0] - 2026-10-13

- **`chock baseline GATE... --keys KEY...` writes only the named keys.** After a file moves, it
  writes the keys of the new path and drops the keys of the old one, and leaves every other key as
  it is. It never raises a key: when a named key measures more than its record, it writes nothing.
- **A new opt-in gate, `lines`, holds the total line count of the tracked files.** It counts as
  `wc -l` does, blank lines included, and leaves out chock's own records under `.chock`. A move of
  lines from one file to another is no change.

## [0.6.0] - 2026-10-13

- **`test` fails when the suite changes a file the repository holds.** A test that writes the file
  it should compare with, such as a snapshot or a generated file, passes without a check. chock
  now hashes each changed file before and after the suite, and names each file whose bytes moved.
  A `Cargo.lock`, a file under `.chock` and a declared command's `outputs` do not count.
- **`testlint` finds a test that returns before it checks.** The new `early-return` rule names a
  test that returns before anything in it can fail, with an assertion after the return. A
  `return` in a closure, a nested function or an `async` block does not count.
- **Annotations and a job summary in GitHub Actions.** A run in Actions writes an error annotation
  at each finding, up to 10 and then a count, and a table of every gate to the job summary.
- **New gate `toolchain`, on by default.** It fails when a `rust-toolchain` file names a channel
  that moves, such as `stable` or `nightly`, and not a release or a dated nightly.
- **New gate `shellcheck`, opt-in.** It ratchets what shellcheck says about each shell script the
  repository tracks, per file and check.
- **A declared command can name its `outputs`.** The command's gate fails at each named file whose
  bytes the run changed, so a committed generated file cannot go stale.
- **`chock init --global` installs the Rust that `rust-version` names.** Run in a crate, it
  installs that release with rustup, so `msrv` runs in CI and does not stop at a missing toolchain.
- **A record follows a function that moved to another file.** A ratchet that keys each function
  by file and name read a moved function as new debt. Now a new key takes the record of the one key
  of the same name that the run no longer measures, and may not grow past it. The commit moves it.
- **The `crap` record holds one function to a line.** chock writes `.chock/crap-baseline.json`
  without cargo-crap's `diagnostics` block, which a baseline does not use. A record of 10,000
  functions is about 10,000 lines, not 120,000.
- **New gate `admits`, on in a tree with Lean proofs.** It ratchets each `sorry`, `admit`,
  `native_decide` and `axiom` per Lean file and word, outside comments and strings. Each one lets a
  theorem stand on a step that Lean's kernel never checked. It reads text, so it needs no Lean.
- **`not_mutated` leaves a file out of `mutest`.** Each entry names a Rust file and the `why`, such
  as generated code. chock gives mutest every other source by name, and fails a run on an entry
  with no reason or on a path that is no source mutest mutates.
- **`mutest` documents its skip.** `docs/gates.md` names `#[cfg_attr(mutest, mutest::skip)]` for a
  function that mutation testing should leave out.

## [0.5.4] - 2026-10-13

- **A record goes down at a commit, not at every run.** A `chock run` on work in progress lowered
  the record when an item went away, and the item could come back before the commit. Now only the
  pre-commit hook lowers a record: it writes the lower number into `.chock/baseline.json` and adds
  the file to the commit. A run outside the hook says `measured less for …` and moves nothing. The
  hook leaves the file out of the commit when it holds a change that nobody staged. A first record
  is written as before, and CI still fails a change that does not commit a gain.
- **A commit forgets the records of a deleted file.** A record kept the number of a deleted file,
  so a file that came back at that path could grow up to that number unseen. Now the pre-commit
  hook drops each key of a file that neither the disk nor the repository holds, in each gate that
  counts per file, and says `lowered the record for …`. CI does not fail on such a key.
- **`test` quotes what each failed test said.** A finding names the panic place and up to three
  lines of the panic message, from libtest or nextest output, so the reason needs no second run.
- **`idempotent` shows how the second run ended.** When the suite fails the second time and names
  no test, the finding gives the last three lines of stdout and of stderr.
- **chock's own `crap` record holds every function.** 580 functions were not in the record, so a
  rise in one passed until it was over CRAP 30. The record now holds each one at its score of
  today, and no function it held before gets a higher score.
- **`coverage` leaves out test modules.** A `#[cfg(test)] mod tests` in a file counted as product
  lines that no test ran, such as the arm that says why a test failed. The same module in its own
  `tests.rs` counted nothing. Now `coverage` leaves out the lines of each `#[cfg(test)]` module and
  each `tests.rs` or `*_tests.rs` file. A count can only go down, so no record trips at the upgrade.
- **chock stops a tool at the memory limit.** A Kani harness drove cbmc to 67 GB, and the machine
  stopped answering. Now chock reads each tool's processes once a second. It stops them past
  `CHOCK_MEMORY` MB, or, with no limit set, past half of all memory while less than a tenth stays
  free. The gate says `stopped … at the memory limit` with the size. A tool that a signal ended says
  that SIGKILL most often means the memory limit.
- **The lanes plan within the cgroup that holds the run.** chock read the limit of a container's
  root cgroup only, so inside a job runner's scope it planned for the whole machine. Now the
  tightest cgroup from the process up to the root counts, and `CHOCK_MEMORY` caps the plan.
- **chock's own `binsize` record holds the size of 0.5.4.** The binary grew by 266 KB on Linux
  and 254 KB on Windows from 0.2.0 to 0.5.4, with the features of those releases. The record now
  holds the size CI measured for 0.5.4 on each system.

## [0.5.3] - 2026-10-12

- **`coverage` and `crap` run beside the suite.** `coverage` builds instrumented code in a
  directory of its own, as `miri` and `mutest` do. With jobs for two lanes or more, it now takes a
  lane of its own when its recorded memory fits. `crap` reads the coverage report, so it runs after
  `coverage` in that lane. The suite's lane is shorter by the time of the two gates.
- **`mutest` says which tests failed before any mutation.** mutest stops with exit 4 when a test
  fails in its first run, and writes an incomplete end to its progress record. chock read that end
  as a fault and stopped the run, so the reason was "gave up waiting for cargo: incomplete terminal
  or active invocation". chock now lets mutest end, and the reason names the failing tests. From
  mutest-rs 2b888d3 on, mutest prints what each failed test wrote above its line; chock reads
  past that output, so it names every failed test.

## [0.5.2] - 2026-10-12

- **`crap` no longer trips on a function that only got shorter.** Two lines of a function became
  one, so its coverage went from 88.9% to 87.5% with the same one line untested, its score rose
  by 0.015 and the gate tripped. `crap` now passes a function that has no more branches and no
  more untested lines than the record holds for it. A record written before cargo-crap listed
  the untested lines gives no count, so there the score still decides.
- **`history` runs in a repository whose git history holds an empty commit.** Outpost stores no
  commit that changes no file, so its walk was shorter than the count from git and the gate could
  not run; `outpost git import` could not help. chock now counts the commits that change a file.
- **A suite that fails in a stage after its tests now shows that stage's words.** A runner script
  wrote the rows of the stage that failed to stdout, and the build before it ended on stderr, so
  the reason of `test` held 20 lines of the build and no line of the failure. The reason now
  holds the last lines of each stream that the tool wrote to: 10 of each, or 20 of the one.
- **`test` names the failing tests of a runner that calls `cargo test`.** chock read only the
  failure lines of nextest, so one failing unit test under such a runner gave "cannot run" with
  20 lines of other output. `test`, `idempotent` and `miri` now also read the lines of libtest
  where nextest named no test.
- **`chock init --global` runs the setup line of a tool up to three times.** GitHub answered the
  download of Kani's bundle with a 500, and that one answer failed the whole install on a CI
  runner. chock waits 10 seconds before the second attempt and 20 before the third.
- `docs/gates.md` says why a new public function with no caller trips `measures` and not
  `unreferenced`.
- **`typos` no longer reads a hex id as words.** A tree id of 12 characters in a record that a
  script writes gave two misspellings, and each later commit was refused. A hex id of 7
  characters or more, such as a commit id, is now no word; a project's own `typos.toml` still
  applies.
- **`harness-without-pipefail` gives advice that works for a plain `sh` script.** `dash` refuses
  `set -o pipefail`, so for a `sh` or `dash` shebang the finding now says: a bash shebang with
  `set -o pipefail`, or no pipe.
- The fix text of `miri` says what to do with a test of something Miri does not model, such as
  a file in `/proc`: ignore it under Miri, with the reason. The nightly of 2026-10-10 answers a
  read of `/proc/<pid>/exe` with "not found", which stopped one of chock's own tests.
- The fix text of `testlint` also names the two rules it left out: a name that another test has,
  and the shared temp directory.
- `docs/gates.md` names all five calls that `escapes-the-run-dir` reads, and says that the rule
  reads the body of the test: not what the test does with the path, and not what a helper calls.
- **`chock lean` names fewer traits that must stay.** `single_impl_trait` now counts an impl in
  a file of test code, counts an impl that a macro writes as many, and leaves out a trait whose
  one impl is for a type of another crate, which is an extension of that type.
- **`no-assertion` leaves out a property test.** A test with generated arguments, written
  `name in strategy` in a `proptest!` block, claims that its body panics for no input.
- **`ambiguous-test-name` names only tests with one failure line.** Two tests in two files are
  named when the name and the module path are the same, such as `s3::round_trips` in two crates.
  One name in two modules of a crate is not named now. The finding gives the failure line.
- **`harness-without-pipefail` reads a `case` pattern as no pipe.** A pattern such as
  `x86_64 | amd64)` separates its alternatives with a bar, and 0.5.1 counted it as a pipe.
- **`placement` reports a path dependency written as an absolute path.** The path is inside the
  repository, so 0.5.1 passed it, but a clone at another place cannot build it.
- **`chock edited` reports a file over 1000 production lines**, as the `bigfiles` gate does, where
  the record holds a lower number for it.
- **`crap` leaves out a file of test code:** a `tests.rs`, a `*_tests.rs` and each file below a
  `tests` directory. cargo-crap scored each function of such a file as 0% covered.
- `docs/gates.md` says that a code span with a revision in it, `path:line @ rev`, is no `claims`
  anchor.
- `chock lean FILE` says that lean reads a tree and that `--json` has a row for each file.

## [0.5.1] - 2026-10-10

Two gates of 0.5.0 gave wrong findings. No command, flag or JSON field changes. A record of
`testlint` or `claims` can only go down.

- **`testlint` reads only the files that a cargo target compiles.** 0.5.0 read each `.rs` file,
  so a UI fixture with `#[test] fn test()` counted as a test of the project, and each new fixture
  tripped the gate. A file that no target reaches by `mod`, `#[path]` or `include!` is data now.
- **`ambiguous-test-name` counts the tests of one name.** The finding lists at most 3 of them.
  0.5.0 listed each one, which gave 22861 lines for one tree.
- **`claims` reads a path that starts at `src/` from a root.** 0.5.0 matched each cited path by
  its end, so a note about another repository that cited a line of a `src/` file was checked
  against a file of that name in a crate of this tree. A path that starts at `src/`, `tests/`,
  `examples/` or `benches/` now names a file from the root of the tree, or from a directory above
  the document. Any other path still names the one file that ends in it.

## [0.5.0] - 2026-10-10

No command or flag is removed or renamed. The JSON report of `chock run` does not change. Two
gates are new: `testlint` and `claims`. Two commands are new: `chock sweep` and `chock moved`.

- **`testlint`, a new gate for tests that protect nothing.** It reads each `#[test]` function of
  the tree and reports, by file and rule: a test that asserts nothing, an assertion that is always
  true, `#[ignore]` with no reason, `#[should_panic]` with no `expected` text, a placeholder name,
  a name of one word, a name that two tests have, a test that reaches the shared temp directory
  or the home directory, and a shell script in `bin/` or `scripts/` that pipes with no `pipefail`.
  A test asserts through a helper of the test code too, also when it gives the helper to a runner
  by name. `// test-lint: allow(<rule>) — <reason>` in a test leaves one rule out for that test.
- **`claims`, a new gate for documents that the tree contradicts.** It reads each `.md` file and
  reports a code span that cites a line past the end of its file. A comment `absent:` lists the
  symbols and paths that the tree does not hold, and the gate reports each one that the tree does
  hold. `absent-by-design:` needs a reason. `doc-check: foreign` marks text about another tree.
  A fenced block claims nothing.
- **Both new gates are ratchets and are on for a new project.** `chock init` switches them on in
  a project that an older chock set up. The first run writes their records, so the debt that a
  tree already holds does not trip; new debt does.
- **`chock sweep REV [PATH...]` proves that a change touched only comments.** It compares the
  tokens of each `.rs` file with its tokens at `REV`. Each file is `clean`, `docs only` or `CODE`,
  and the report gives the first token that differs. It exits 1 when code changed.
- **`chock moved REV PATH...` proves that code only moved between files.** It pools the tokens of
  the named files now and at `REV`, and lists each token that the move lost or added. It exits 1
  when a token was lost.
- **chock is smaller.** 24 private functions that only passed their parameters on are gone; each
  caller now holds the one call. No output changes.

## [0.4.0] - 2026-10-09

No command or flag is removed or renamed. The JSON report of `chock run` does not change. Two
commands are new: `chock lean` and `chock oracle`.

- **`chock lean [DIR]` lists every line a tree could lose.** The `lean` gate reports only what a
  change adds. The command reads the whole tree, with no config and no record, and ranks the
  files by the lines that could go. It finds five kinds of place: a function that only passes its
  parameters on, code repeated in one shape, a module that only re-exports, a trait with one
  implementation, and a struct that mirrors another one through a `From`. Each place has a fix
  and says if it is a fact (`exact`) or a shape that a person must judge (`estimate`). `--tests`
  counts repeated test code, `--min N` leaves out the small files, and `--json` prints each file.
- **`chock oracle` compares two builds of one program.** It runs the old build and the new build
  over the same scenarios, each in its own copy of a fixture with a fixed environment. It compares
  the exit code, stdout and stderr of each step, the output of each probe, and the files that
  each build left. Rules replace text that two honest runs print differently, and an allow file
  holds each difference that a person accepted. It exits 0 when each scenario is equal or allowed,
  1 for a difference, and 2 when a scenario could not be compared.
- **A sequence for an agent that cuts code.** `docs/agents.md`, which `chock init` installs as
  `.chock/agents.md`, gives the steps: `chock lean --json`, one change for each place, a person
  approves, `chock oracle`, `chock run`. chock calls no model and applies no change.
- **`chock init` merges into your `deny.toml`.** Before, a project with its own `deny.toml` got a
  `deny.toml.chock` beside it on each run. Now chock adds each key and table that it ships and
  the project does not set, and keeps each line of the project. A `deny.toml` that already has
  them is `unchanged`.
- **`chock init` updates `.chock/agents.md` in place.** Before, a contract from an older chock
  got an `agents.md.chock` beside it. Now chock replaces a file that it wrote, and keeps a file
  that the project wrote under that name.
- **`lean` reads past a file that does not parse.** Before, the first such file stopped the gate
  with no findings. Now the gate shows what every other file holds and names each file it could
  not read. It still exits 2 and records nothing, and `chock baseline lean` still refuses.
- **`miri` does not stop a slow test on a slow machine.** Each test had five minutes under Miri,
  and a group stopped after 6 minutes with no test ended. A test that took 90 s on a 32-core
  machine took more than five minutes on a Windows CI runner, so the gate tripped there on correct
  code. Now one test may run for `CHOCK_TIMEOUT`, 30 minutes by default. A test that runs past
  it is stopped and named after that one wait: chock reads the name from the output of the group
  it stopped, and nextest runs only the other tests of that group again. Under nextest the limit
  is one minute less, and a `default-miri` limit in the project's own nextest settings wins there.
- **The release binary is built with `opt-level = "z"`.** It was `"s"`. The two commands add
  code, and with `"s"` the Linux binary is 3.85 MB, which is over the `binsize` limit. With `"z"`
  it is 3.61 MB, so no record changes. `chock lean` on chock's own tree takes 0.03 s longer.
- **One compiler process for every gate: decided against.** `docs/gates.md` gives the reasons.
  Each compiler tool needs a different build of the same source, and most of a run is code that
  executes.

## [0.3.0] - 2026-10-08

No command or flag is removed or renamed. The JSON reports do not change. The `lean` record
changes its unit, so a project that recorded `lean` runs `chock baseline lean` once.

- **`lean` finds code that could be written once.** Before, it counted only the private functions
  that pass their parameters on. Now it also reads each statement and match arm as a shape, where
  names and literals are values. A run of 3 lines or more that repeats, with at most 4 values that
  differ, is a group. The finding names the merge: one function with a parameter for each value,
  one table for copies side by side, or a call to a function whose whole body is one copy. It gives
  the lines that the merge removes, less the lines that the function and its calls add. Each copy
  is a place, `copy i of k` or `row i of k`. A group counts when it removes 6 lines or more.
- **`lean` reads tests.** Production code, the tests in each `src` directory and the tests in each
  `tests` directory are apart: no group mixes them. Two more merges are named: one function that
  takes the one statement that differs as a closure, and one test that loops over a table of
  cases where whole test bodies repeat.
- **`lean` counts what rustfmt writes.** A function merges at most 6 values that differ, and a
  table at most 12, one column each. A call or a row wider than 88 columns costs a line for each
  value and 2 more, because rustfmt breaks it over lines. A copy can bind at most 3 names that
  later code reads, and the merged function returns them.
- **`lean` counts removable lines.** Each file holds its share of each group, and the lines of each
  function that only passes its parameters on. The unit is now `removable line(s)`. A record in
  the old unit, `forwarders`, makes the gate report that it cannot run, and names the command.
- **`lean` leaves out what a merge cannot take.** Copies that differ in a string that a macro
  reads do not merge, except format strings with the same placeholders: the function passes the
  text that differs to a placeholder of its own. Nor do copies where later code reads more than 3
  names that they bind. A file that a tool wrote is left out: a part of its path is `generated`, or
  one of its first 5 lines says so.
- **Not yet in `lean`.** A production function that only tests call, and copies of the fields of
  one struct that a `derive` would write.
- **A project in a subfolder of a repository gets its hooks.** Before, `chock init --local` in a
  folder such as `crates/tova` wired no hook, because it found no `.git` there. Now it declares
  each hook at the top of the repository under a name of its own,
  `hook.chock-pre-commit@crates/tova`, which runs `chock hook pre-commit --project crates/tova`.
  `--project` moves the hook into that folder before it runs. Each project in one repository keeps
  its own hooks, and `chock doctor` checks only its own. This needs git 2.54. An Outpost repository
  gets an entry `chock@<path>` in `.outposthooks.toml`.
- **`chock init` moves its pins in `tool-versions.env` in place.** Before, a pin file that the
  project had changed was rewritten in chock's order. Now each line that chock pins takes chock's
  value where it stands, with its comment. The project's own lines stay as they are, and a pin
  that the file did not hold is added at the end.
- **`chock init` switches on a passing gate that is newer than the config.** Before, a project
  whose config an older chock wrote kept new gates such as `splits` and `lean` off. Its
  `wiring` gate then refused the next commit. Now, where the config turns `wiring` on, init tries
  each gate that is off and needs no compiler, and switches on each one that passes. It names them.
  Where `wiring` is off, init does not change the config.
- **Miri groups take every n-th test.** Before, each group held 32 neighbouring tests, so the slow
  tests of one module shared a group. On chock's own suite with 32 cores, one group took 203 s,
  and the others waited for it. Now each group takes every n-th test of the list. From the measured
  test times, the groups take about 100 s on 32 cores. On 3 or 4 cores the time does not change.
- **`miri` prints one summary line.** It names the build time, the number of groups, how many ran
  at once, and the sum of the test times.
- **The documents match the code.** The CI and hooks guide describes the declared git keys, older
  git, Outpost hooks, Miri groups, `--fast --ci`, `CHOCK_TIMEOUT` and `CHOCK_JOBS`. The guide lists
  every report field and every file `init` writes. A check found 23 points; the others are
  corrected in the README, the gate list, the configuration keys and the agent skill.
- **Tests that start git stay out of Miri.** Miri cannot start a process, so these tests are
  ignored under Miri, as the other tests that start a process are.
- **`chock init --local` writes no `justfile`, and `just` is not pinned.** chock is the runner:
  `chock run <gate>` runs each gate. A project can delete the `justfile` that init wrote before.
- **`fmt` leaves out files outside the project.** `cargo fmt --all` also checks path dependencies,
  and one in another repository is not this project's to format. If the output was cut before it
  named a file in the project, the gate cannot run.
- **CI tries each nightly install 3 times.** A download from static.rust-lang.org failed once on
  a runner's network.

The tests and flags of the other gates do not change.

## [0.2.0] - 2026-10-07

No command or flag is removed or renamed. The JSON reports add fields and remove none.

- **`splits`, a new gate.** It names a part of a file, 100 lines or more, that only one private
  item uses. It reads files of 200 to 1000 production lines; `bigfiles` names the parts of a
  larger file. That part can be a module of its own. The finding gives the part's lines and the item
  that leads into it. A `pub` item is never such a lead, because a move needs a re-export.
- **`lean`, a new gate.** It counts the private functions that only pass their parameters on to
  another call, unchanged and in order. The caller can make that call itself. The finding names
  each such function and the call to make in its place.
- **Leads that never trip a gate.** Where the source alone cannot settle a shape, `lean` reports
  a finding with `grade` set to `candidate`: a function of up to five lines with one statement
  and one caller, two arms next to each other with one body, a private trait with one `impl`.
- **Findings say where and what to do.** A finding in the JSON report can carry `places`, the
  other places it is about, and `fix`, the change that clears it. `duplication`, `complexity`,
  `splits` and `lean` fill them in. `schema/run-v1.json` now names both fields and `grade`, and
  a test holds the schema to the report.
- **Both new gates are on for a new project.** A project set up before 0.2.0 keeps its list:
  `chock enable splits lean` switches them on, and the next run outside CI writes their records.
- **More gates keep their verdict.** `coverage`, `crap`, `miri` and `bsize` now keep a verdict
  under a key of everything they read, as `test`, `mutest` and the other slow gates did. A later
  run or a hook recalls it, and the row says `recalled`. `chock run --no-cache` judges every
  gate again, and `chock cache clear` removes the kept verdicts. A project with its own coverage
  command names the tools that command calls under `coverage_tools`.
- **`chock run` writes the first record.** A gate with no record takes it from its first run
  outside CI, and the run prints `wrote the first record for …`. `chock baseline` is no step of
  the setup now; it stays for a record that you raise on purpose. CI writes no record, so a
  ratchet with none is `CANNOT RUN` there.
- **Touched files are held to zero from the first day.** `chock init --local` lists under
  `clean_when_touched` each ratchet that it switched on, where the ratchet keeps a number for
  each file and measures the same on every machine. A project that has a config keeps it.
- **A `clean_when_touched` entry that can hold nothing is refused.** A gate whose record is for
  the whole project, such as `binsize`, passed that list in silence before.
- **`chock init --global` waits out a dropped link.** A rustup or git download that the network
  fails is tried again after 10 s and after 30 s. A third failure names the command, the error and
  what to check. The cargo-mutest build prints each step, so a long step does not look like a hang.
- **Miri runs chock's own suite.** Each test that Miri cannot run, or did not end in 15 minutes,
  is marked with the reason.
- **A compiler crash leaves no file in the project.** rustc wrote `rustc-ice-*.txt` into the
  tree, and `typos` read it on the next run. Now the crash goes to the gate's output only, unless
  `RUSTC_ICE` names a place.
- **`miri` names a stuck or failed test.** Each test has five minutes under Miri. A test past
  that stops, and the finding names it. Before, one stuck test used the whole run's limit and was
  not named. A failed assertion is named too; before, the gate said that it could not run. A
  `default-miri` profile in the project's own nextest settings still wins.
- **`miri` compiles the crate once for each group of tests, not once for each test.** Under
  nextest, each test started its own Miri process, and each process compiled the crate again. Now
  one Miri process runs up to 32 tests of one binary, and the groups run at the same time on the
  lane's cores. The tests and flags are the same. A group that fails or stops runs again under
  nextest, one test to a process, so the finding names each test as before. On 53 of chock's own
  tests, the work went from 169 s to 74 s.
- **`miri` counts the memory of one interpreter, not one build job.** The limit was one group for
  each 2 GB free, so a 7 GB Mac with 3 cores could not use all its cores. Now the limit is one group
  for each 512 MB free. Chock's own suite peaked at 5968 MB in all on 32 cores.
- **`miri` stops a group that waits on one test past its limit.** A group waited up to 30 minutes
  on a test that ran too long. Now it stops after 6 minutes with no progress, and nextest runs its
  tests under their own 5-minute limit. On smoltcp, Miri took 2312 s.
- **`miri` stops when a group shows that Miri cannot emulate the code.** Before, nextest ran the
  group's tests again and met the same refusal. The result is `cannot_run` in both cases. On
  progenitor, the gate took 740 s to give that answer.
- **`miri` has no limit on the whole run.** The run stops only when no test ends and no crate
  builds for `CHOCK_TIMEOUT` (30 minutes). Before, a suite or a CI part with many tests failed at
  30 minutes in all, even when each test kept to its own limit.
- **`mutest` has no limit on the whole run.** The run stops only when mutest prints no line for
  `CHOCK_TIMEOUT` (30 minutes). Before, chock's own mutest on macOS stopped at 30 minutes in all,
  while it still confirmed its timeouts one by one.
- **`mutest` and `miri` run beside the other gates when they fit in memory.** Each gate's report
  now holds `peak_mb`, the most memory its processes held at once (Linux only). `mutest` and
  `miri` build in directories of their own. On the next run, each takes a lane of its own when
  the recorded peaks of all that would run at once fit in three quarters of the free memory. A
  gate with no record runs in turn, as before. The `miri` report also holds `tests_ms`, each
  test's time, so the next run starts the slowest tests first.
- **chock reads the free memory on macOS and Windows.** Before, it read it only on Linux, so a run
  on macOS or Windows ran one build job at a time. Now `vm_stat` on macOS and a performance counter
  on Windows give it, and the job count follows the cores and the memory, as on Linux. With
  `CHOCK_JOBS` set, chock does not read the memory.
- **chock's own CI runs the whole Miri suite as one job on each system.** That job takes the time a
  user's `chock run miri` takes on one machine. One push now starts 10 jobs. Before, it started 55,
  and 45 of them were parts of the Miri suite.
- **A run longer than the deadline keeps its lock.** The holder refreshes the lock while it runs.
  Before, a second run took over the lock of a live run after 30 minutes.
- **`mutest` trusts a timeout that it confirmed.** A mutest that re-runs each timed-out mutation
  alone with a longer limit prints `timeouts confirmed:`. Each timeout left is then a hang, and
  the finding says so. The 2% limit on timeouts applies only to a mutest without this line.
- **`chock run --skip=GATE,...` leaves gates out of a run.** CI can then run a slow gate in a
  job of its own, at the same time as the job with every other gate. chock's own CI runs `miri`
  and `mutest` this way. A name that is not a gate is refused.
- **`mutest` joins its targets.** A mutation is a survivor only when every target that ran it
  missed it. Before, a miss in one target counted even when another target detected it.
- **`mutest` names each mutation that timed out.** Each one is a finding at its file and line,
  with `grade` set to `candidate`. Before, one line gave only a count.
- **`chock init --global` needs no project.** Outside a project, or in one with no
  `tool-versions.env`, it installs the pins this chock ships. Before, it stopped with "cannot
  read", so the first step that the README gives each machine failed.
- **A release checks the runs on `main`, and does not repeat them.** A `v*` tag publishes only
  when the `ci.yml` run on `main` for the tagged commit passed on the three systems and its
  `corpus.yml` run passed on the nine projects. Each push to `main` starts `ci.yml`, and a
  release starts `corpus.yml` by hand on the same commit.
- **`miri` runs one part of its suite.** `chock run --miri-partition=K/N` runs part K of N, as
  nextest's `count:K/N` partition splits the tests. CI can run the N parts as jobs at once. Each
  part keeps its verdict under a key of its own.
- **`crap` leaves out `build.rs`.** No test can reach a build script, so its score says nothing
  about the tests.
- **The run lock names its holder.** A second run gives the first run's pid, command and how long
  it has held the lock. It advises a delete of the lock only when that run may have exited.
- **chock runs on code that its authors did not write.** The `corpus` workflow, started by hand,
  runs every gate twice on nine public Rust projects at pinned commits. It fails on a crash, a
  gate with no row, or a gate that passed and then tripped on the same tree.

## [0.1.1] - 2026-10-06

No command or flag is removed or renamed, and the JSON reports keep their shape. The text that
chock prints changed: a program that reads it, and not `--json`, must be checked.

- **A missing tool names its install.** A gate that cannot run because its tool is missing, or is
  another build of it, adds a `fix` line: the command that installs the tool. The line is in the
  text and in the JSON report, for `chock run` and for `chock baseline`.
- **mutest.** `chock init --global` builds Outpost's fork of mutest-rs from the newest commit of
  its `main`, with the nightly that commit names. Upstream mutest-rs prints the same version and
  refuses the fork's flags, so a mutation run first asks `cargo-mutest` whether it is the fork.
  `chock doctor` shows the installed commit against `main`, and fails where the fork is missing,
  is another build, or is behind.
- **Miri.** `chock init --global` installs the `nightly` toolchain with its `miri` and `rust-src`
  components. `chock doctor` has a row for Miri where the project runs the `miri` gate.
- **`crap` findings say why.** A finding shows the function's complexity and coverage now and on
  record, says which of the two got worse, and what to do about it.
- **`deps` names an unlicensed crate.** `cargo deny` reports a crate with no licence without a
  place in a file. That was `CANNOT RUN` with the tool's raw output; it is now a finding, and it
  says to add a `license` field where the crate is yours.
- **`msrv` says how to start.** A `Cargo.toml` with no `rust-version` gets a `fix` line.
- **Help.** `chock --help` groups the commands by task: set up, every day, choose the gates,
  called by the hooks. `chock help` and `chock help init` work.
- **One word.** The output says "gate" for a gate; "check" is only a row of `chock doctor`.
  Counts read `1 gate` and `3 gates` in place of `gate(s)`. `chock init` puts the opt-in gates on
  one line, and says that on does not mean passed.
- **`chock stage` and `chock slop`.** `chock stage` answers `runs at ci`. `chock slop FILE` says
  that `chock edited FILE` reads one file. `chock slop` and the edit hook use one wording for a
  long comment block.
- **`chock explain`.** A reason for `CANNOT RUN` prints once. A name that is no gate gets the
  list of gates, as `chock run` gives it. `chock enable` reads right for one gate.
- **Docs.** The README is a short front page. The guide, the gate reference, the configuration
  and the hooks and CI pages are under `docs/`.
- **Release.** One workflow runs on a tag. It publishes the crate only after every gate passed on
  Linux, macOS and Windows and each prebuilt binary started from its archive.

## [0.1.0] - 2026-10-06

First release.

chock runs checks over a Rust project. Counted checks compare every file and function with the
number committed for it in `.chock/baseline.json`: code the record has never seen must be clean, a
recorded count may not grow, and a count that shrinks is locked in, so existing debt only goes down.

- **Records.** A run lowers the record where it measured less; CI fails a change that does not
  commit the lower number. `strict` holds a check to zero, and `clean_when_touched` holds it to
  zero in each file a change touches. `chock baseline` raises a record deliberately, and
  `chock baseline --lower` records a gain on a check that varies by machine, `crap` included.
  macOS and Windows keep their own records of `binsize`, `bsize`, `coverage`, `crap` and `mutest`.
  A run lists what got worse; `chock explain` lists all the debt on record, largest first.
  A count that the record does not hold fails when it is above zero, in every counted check.
- **Nothing held back.** `test` and `miri` run every test after a failure. `lint` runs clippy when
  formatting differs. `doc` builds every package after one fails. `deps` names each `cargo deny`
  check that has no section in `deny.toml`. `crap` holds two functions with one name in one file
  each to its own score on record, in file order, and a pass says how many functions the record
  lacks. `mutest` says how many mutations timed out, and a local run mutates the whole crate where the
  touched files alone pass the 2% limit on timeouts. `coverage` names every line no test ran in a
  file that is past its record. A list or a failure read from a tool output that was cut says so.
- **Contract.** Exit codes `0` passed, `1` failed, `2` could not run. A check that measured nothing
  never reports a pass. `run`, `gates`, `explain`, `doctor`, `survey`, `edited` and `slop` take
  `--json`, and `schema/` holds the shape of a run's report, the config and the baseline. Every
  check in a report carries `verdict` and `rerun`; every finding carries `file` and `message`, and
  `line`, `item`, `measured` and `baseline` where the check has them.
- **Checks.** 53, listed by `chock gates`: native analysis over `syn` (complexity, duplication,
  nesting, dead code, `unsafe`, comments, manifests), pinned external tools (tests, coverage,
  mutation testing, advisories, unused dependencies, typos, binary size), Kani proofs, and Outpost's
  measures.
- **Where it runs.** An editor hook on each file written, `pre-commit` for the checks that need no
  compiler, `pre-push` for the rest, and CI for everything but `local_only`.
- **Version control.** git and Outpost. A crate below its repository's root is read from that
  repository. Only `src/project/vcs.rs` runs a version-control command.
- **Tooling.** `tool-versions.env` pins every external tool. `chock doctor` reports drift;
  `chock init --global` installs the tools, and `chock init --local` writes the hooks and enables
  the checks the tree already passes. After you install a newer chock, `chock init` moves the
  project's pins to it and keeps each key chock does not set.
