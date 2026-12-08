# Hooks, stages and CI

chock runs at four steps. Each later step runs the gates of the earlier steps again.

```
   while you write     at commit             at push               in CI
  ┌───────────────┐   ┌───────────────┐   ┌───────────────┐   ┌───────────────┐
  │ editor hook   │ ► │ pre-commit    │ ► │ pre-push      │ ► │ chock run --ci│
  │ the file just │   │ stage commit: │   │ stage commit  │   │ every stage   │
  │ written       │   │ gates that    │   │ and push:     │   │ but manual    │
  │               │   │ need no       │   │ + the gates   │   │               │
  │               │   │ compiler      │   │ that compile  │   │               │
  │               │   │ + commit-msg  │   │               │   │               │
  └───────────────┘   └───────────────┘   └───────────────┘   └───────────────┘
     on every edit        seconds             minutes          cannot be skipped
```

`chock init --local` installs the editor hook and the git hooks. CI is yours to add; see
[CI](#ci).

## Stages

Each gate has a stage. A gate that needs no compiler starts at `commit`, and a gate that compiles
starts at `push`. A gate that builds the project a second way or runs the suite a second time
starts at `ci`: `commands-build`, `idempotent`, `msrv` and `unused-deep`. Then a push waits for one
build and one run of the suite. `chock gates` shows the steps that run each gate.

| stage | runs at |
|---|---|
| `commit` | the pre-commit hook, the pre-push hook and CI |
| `push` | the pre-push hook and CI |
| `ci` | CI only |
| `manual` | only a `chock run` that somebody starts; `chock doctor` names the gate, because nothing enforces it |

`chock stage` moves gates when the default does not suit the project. One word names the first
step, as in the table. Steps joined by commas name the steps themselves, and no other step runs the
gate; `--only` does the same for one step:

```sh
chock stage binsize ci            # a full release build, too slow for the push on this workspace
chock stage binsize push          # back to the default: chock removes the entry
chock stage typos commit --only   # the pre-commit hook alone: not again at the push, not in CI
chock stage coverage push         # coverage before each push and in CI
chock stage fmt commit,ci         # each commit and CI, but not again at the push
```

The config holds a word or a list: `"stage": {"typos": ["commit"], "binsize": "ci"}`. A plain
`chock run` runs every gate that is on, whatever its steps. A gate under `local_only` keeps its
steps less CI.

## A fast push

A push runs the suite once, and only for the packages that the change reaches.

```
   test + coverage ──► one coverage run ──► both verdicts, and crap reads its report
   changed files ────► their packages ───► + each member that depends on one ──► --package ...
```

- **One run.** When `test` and `coverage` both run, and the `runner` and the `coverage` command are
  chock's own, the coverage run gives the `test` verdict too. It fails where no test exists, as the
  runner does. A `runner` or `coverage` command of your own keeps two runs.
- **The packages the change reaches.** The pre-push hook runs the suite for each member that holds
  a changed file, and for each member that depends on one of those. `coverage` and `crap` judge
  only the files of those members, and every other file keeps its record. The hook says which
  members it runs.
- **Everything runs** when the branch has no upstream, nothing changed, or a change reaches every
  member. A change to `Cargo.toml` or `Cargo.lock` at the root, a toolchain file, `.cargo/config`,
  nextest's own config file, `.chock/config.json`, or a file that no member holds also runs everything.
  So does a `runner` or `coverage` command of your own, because chock cannot narrow it.
- **CI runs every package.** A narrowed run writes no first record, and `chock run` never narrows.

## Kept verdicts

A gate that passed on the same files is not judged again. The verdict store is in the clone's git
directory, so every worktree of the clone shares it:

```
   <git dir>/chock/verdicts/<gate>.json      every worktree of this clone
   .chock/cache.jsonl                        committed: every clone of the repository
```

- **Committed passes.** When the pre-commit hook passes, it writes each pass that it holds for the
  committed files to `.chock/cache.jsonl`, one line for each gate, and adds the file to the
  commit. Another clone with the same files then recalls those passes. The hook skips this for a
  commit of some files only, such as `git commit -- PATH`.
- **The key of a committed pass** holds the files, the config, the record, the chock version and
  the tool versions, with the system, such as `linux-x86_64`. It holds no binary of one machine.
  It holds the bytes of each file, so where git changes line ends at checkout (`core.autocrlf`),
  a clone recalls a pass only for files with the same line ends.
  A gate that reads the commits or the change set keeps its passes local.
- **Merges.** `.chock/.gitattributes` gives the file git's `union` merge, so two branches keep the
  lines of both. A line whose key no longer matches the files answers nothing.
- **CI judges every gate again.** It never reads `.chock/cache.jsonl`.

## The editor hook

`chock edited --hook` runs after every file an agent writes. It reports only what the commit would
refuse for that file. These are silent: a gate that is off, a directory the gate never reads, and
debt the baseline already accepts. A gate under `clean_when_touched` reports the accepted debt too,
because the edit touches the file.

The hook answers on stderr with exit 2, which is how Claude Code hands a hook's answer back to the
model. Other editors can call `chock edited <path>`, or pipe a path or the editor's JSON to
`chock edited --hook`. Only `--hook` reads stdin. A file that is not text, such as a font, holds
nothing that a rule reads, so `chock edited` skips it.

## The git hooks

On git 2.54 and later the hooks are declared in `.git/config`, two keys for each of `pre-commit`,
`commit-msg` and `pre-push`:

```ini
[hook "chock-pre-commit"]
    command = chock hook pre-commit
    event = pre-commit
```

They run beside any hooks you keep in `.git/hooks`. The setting is per clone, so each clone runs
`chock init --local` once.

Older git gets `core.hooksPath` pointed at `.chock/hooks`, which holds one stub file for each hook.
If `.git/hooks` already holds hooks of your own, or `core.hooksPath` points somewhere else, chock
changes nothing: it prints a note, and its hooks do not run until you wire them. After an upgrade
to git 2.54, `chock init --local` declares the hooks, deletes its stubs and unsets the path it set.

A project in a subfolder of a repository, such as `crates/tova`, declares its hooks at the top of
the repository under names of its own: `hook.chock-pre-commit@crates/tova.command = chock hook
pre-commit --project crates/tova`. `--project` moves the hook into that folder before it runs.
Each project in the repository keeps its own hooks. This needs git 2.54; older git gets a note and
no stubs, because a stub directory would replace the hooks of every other project.

In an Outpost repository, chock declares one `[[pre-commit]]` entry named `chock` in
`.outposthooks.toml`, and trusts that file when chock wrote all of it. Outpost runs only
`pre-commit` hooks, so there is no message check and no push gate there. A project in a subfolder
gets its own entry, named `chock@<path>`.

`git commit --no-verify` and `git push --no-verify` skip both git hooks. CI is the step that nobody
can skip.

## CI

Install the pinned tools, then run every gate but the `local_only` ones:

```yaml
- uses: actions/checkout@v7
  with:
    fetch-depth: 2           # `clean_when_touched` compares HEAD with its parent
- uses: cargo-bins/cargo-binstall@main
- run: cargo binstall -y chock
- run: chock init --global   # the tools, prebuilt, at the versions in tool-versions.env
- run: chock run --ci
```

`chock init --global` also fetches every pinned download that `tool-versions.env` names. A job that
needs only the downloads, not a cargo tool, can run `chock init --downloads` instead.

A tool that `tool-versions.env` pins to a git commit, with `X_GIT` and `X_REV`, has no prebuilt
file, so `chock init --global` compiles it. That step takes some minutes.

`chock run --fast --ci` runs only the gates of the commit set, with CI's rules. chock's own CI runs
it as a quick first job on Linux.

Inside GitHub Actions, a run also writes an annotation on stderr for each finding of a gate that
tripped, and for each gate that could not run. The pull request shows each one beside its line.
GitHub keeps 10 errors from one step, so chock writes the first 10 and one notice that counts the
rest. chock also appends a table of each gate, its result and its rerun command to
`$GITHUB_STEP_SUMMARY`. Outside Actions, a run writes neither.

Three environment variables change how a run uses the machine:

| Variable | Default | What it sets |
|---|---|---|
| `CHOCK_TIMEOUT` | 1800 (30 min) | The seconds one tool may run before chock stops it. The time that cargo waits for another run's lock has a limit of its own, as long. |
| `CHOCK_JOBS` | the cores, as memory allows | The build jobs at once. chock then does not read the memory. |
| `CHOCK_MEMORY` | what is free | The MB one run may use. Gates run side by side only while their recorded peaks fit, and chock stops a tool whose processes hold more. |

chock reads the free memory from `/proc/meminfo` and from each cgroup that holds the run, so the
limit of a container or of a job runner's scope counts. With no `CHOCK_MEMORY`, chock stops a tool
whose processes hold more than half of all memory while less than a tenth stays free. The gate then
says `stopped … at the memory limit` with the size, and does not pass. On a CI service's runner,
where the `CI` variable is set and is not empty, `0` or `false`, only `CHOCK_MEMORY` stops a tool:
the runner serves one job, and the service ends a job that runs out of memory.

`chock init --global` installs [cargo-binstall](https://github.com/cargo-bins/cargo-binstall) first,
then every other tool from its own prebuilt release, in minutes; a tool with no release for the
platform is compiled. [`SECURITY.md`](../SECURITY.md) says what that trades.

A commit that measures less than the record lowers `.chock/baseline.json`: the pre-commit hook
writes the lower number and adds the file to the commit. A `chock run` outside the hook moves no
record, so work in progress that loses an item and gets it back trips nothing. When the file holds
a change that nobody staged, the hook leaves it out of the commit; commit it yourself. CI fails a
change that does not commit the lower number, so the record in the repository is always the true
one. The hook says how far each record went down, such as `lowered the record for slop (9 to 4)`,
and writes its own version into the file's `chock` field.

At a commit the hook also writes a `crap` record from an older chock again in the compact layout,
one function to a line, with the same scores. It adds the file to the commit, unless the file holds
a change that nobody staged.

CI writes no record. A ratchet whose first record no change committed is `CANNOT RUN` there:
run `chock run GATE` outside CI and commit `.chock/baseline.json`. A gate that keeps a record for
each system, such as `coverage@macos`, needs that run on that system.

Two branches that both lower the record can conflict in `.chock/baseline.json`. Keep the lower
number for each key.

### A long Miri suite

`miri` interprets each test, tens of times slower than a normal run. chock builds the tests once,
lists them, and runs them in groups of up to 32 tests, each group in one Miri interpreter. Each
group takes every n-th test of the list, so the slow tests that sit side by side in one module go
to different groups. Groups run at once, one for each core, and one for each 512 MB of free memory.
When the last run recorded each test's time, the slowest groups start first.

One test may run for `CHOCK_TIMEOUT`, which is 30 minutes by default. No shorter limit applies, so
a slow CI machine does not stop a test that a faster machine ends. A test that runs past the limit
is stopped, and the finding names it. chock reads the name from the output of the group it
stopped, so nextest runs only the other tests of that group again. Under nextest the limit is one
minute less, and a `[profile.default-miri]` limit in the project's own nextest settings wins over
it. Only `CHOCK_TIMEOUT` limits the whole run. At the end, chock prints one line: the build time, the number of groups, how many ran at once, and
the sum of the test times.

Where the suite does not fit one CI job, split it into parts: `--miri-partition=K/N` runs part K
of N, each test weighed by its time in `.chock/part-times.json` (the `tests_ms` of
`.chock/last-run.json`), so the parts take about the same time. Miri interprets the code of the system
that `target` in `.chock/config.json` names on any host, so a Linux runner can run each system's
parts, as chock's own [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) does. `--skip`
leaves a slow gate out of the other job, so all jobs run at once:

```yaml
- run: chock run --ci --skip=miri                                # every gate but miri
- run: chock run --ci --miri-partition=${{ matrix.part }}/4 miri # parts 1 to 4, one job each
```

Each part keeps its verdict under a key of its own.

## Update chock

```sh
cargo binstall chock   # or `cargo install chock`
cd your-project
chock init             # moves the pins in tool-versions.env to this chock, and installs the tools
chock run              # a newer tool can count differently
```

Commit `tool-versions.env` with any baseline that changes. `chock init` sets each pin that chock
sets to the new chock's version, and keeps each key chock does not set. A version that the project
raised past chock's pin also stays, since `init` never lowers a tool. No project pins chock: CI
installs the newest, and `chock init` removes the `CHOCK_VERSION` line that an older chock wrote.
`chock init --global` does not replace a newer chock with an older pin. A tool already at its pin
stays, so only the pins that moved are installed.
