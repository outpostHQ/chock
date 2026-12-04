//! Watches the progress journals mutest writes and fails the run when a test passes its deadline.
//! Only a matching end record closes a deadline; no other output extends one.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::progress::hex_id;

mod journal;
use journal::Journal;

/// The most journals open at once: mutest writes one for each test binary, and a journal with its
/// terminal row read holds no file handle and frees its place, so a workspace may have more.
const FILES_LIMIT: usize = 128;

pub(crate) struct Watch {
    directory: PathBuf,
    nonce: String,
    identity: (u64, u64),
    started: Instant,
    files: BTreeMap<String, Journal>,
}

/// Makes an owner-only directory, and reads what it is once made.
fn create_private(directory: &Path) -> Result<std::fs::Metadata, String> {
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(directory)
        .and_then(|()| directory.symlink_metadata())
        .map_err(|error| format!("cannot create private mutation progress directory: {error}"))
}

/// Whether this user owns what `metadata` describes, with exactly the permission bits `mode`.
fn owned(metadata: &std::fs::Metadata, mode: u32) -> bool {
    metadata.uid() == rustix::process::geteuid().as_raw()
        && metadata.permissions().mode() & 0o777 == mode
}

fn identity(metadata: &std::fs::Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

/// Sixteen bytes from `source`, the system's random device outside a test, as hex.
fn random_nonce(source: &Path) -> Result<String, String> {
    let mut bytes = [0; 16];
    File::open(source)
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|error| format!("cannot allocate mutation run identity: {error}"))?;
    Ok(bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    }))
}

impl Watch {
    pub(crate) fn create(root: &Path) -> Result<Self, String> {
        let nonce = random_nonce(Path::new("/dev/urandom"))?;
        let parent = root.join("target/test-scratch");
        std::fs::create_dir_all(&parent).map_err(|error| error.to_string())?;
        let parent = parent.canonicalize().map_err(|error| error.to_string())?;
        if !parent.starts_with(root) {
            return Err("mutation progress directory escapes the project".to_string());
        }
        let directory = parent.join(format!("mutest-progress-{nonce}"));
        let metadata = create_private(&directory)?;
        Ok(Self {
            directory,
            nonce,
            identity: identity(&metadata),
            started: Instant::now(),
            files: BTreeMap::new(),
        })
    }

    pub(crate) fn environment(&self) -> Result<[(&'static str, String); 2], String> {
        let path = self
            .directory
            .to_str()
            .ok_or("mutation progress path is not UTF-8")?;
        Ok([
            ("MUTEST_PROGRESS_DIR", path.to_string()),
            ("MUTEST_PROGRESS_NONCE", self.nonce.clone()),
        ])
    }

    pub(crate) fn poll(&mut self) -> Result<(), String> {
        let mut seen = Vec::new();
        let directory = self.inspect_directory()?;
        for entry in std::fs::read_dir(directory).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "non-UTF-8 mutation progress filename")?;
            let (pid, instance) = journal_name(&name, &self.nonce)?;
            if !self.files.contains_key(&name) {
                self.admit(&entry.path(), &name)?;
            }
            let journal = self
                .files
                .get_mut(&name)
                .ok_or("mutation progress file disappeared")?;
            journal.update(&entry.path(), self.started)?;
            if let Some(header) = journal.progress.header() {
                if header.instance_id != instance || header.pid != pid {
                    return Err(
                        "mutation progress filename does not match its instance".to_string()
                    );
                }
                if !journal.correlated {
                    correlate(header.pid, header.start_ticks, &header.exe)?;
                    journal.correlated = true;
                }
            }
            journal.progress.check(self.started.elapsed())?;
            seen.push(name);
        }
        if self.files.keys().any(|name| !seen.contains(name)) {
            return Err("mutation progress file was removed during execution".to_string());
        }
        Ok(())
    }

    /// Opens the new journal at `path`, unless `FILES_LIMIT` journals are open already.
    fn admit(&mut self, path: &Path, name: &str) -> Result<(), String> {
        let open = self.files.values().filter(|it| it.file.is_some()).count();
        if open >= FILES_LIMIT {
            return Err(format!(
                "too many mutation progress files: {open} test binaries run at once"
            ));
        }
        let journal = Journal::open(path, &self.nonce)?;
        self.files.insert(name.to_string(), journal);
        Ok(())
    }

    /// The private directory, once it is still the one the watch made, owner-only.
    fn inspect_directory(&self) -> Result<&Path, String> {
        let metadata = self
            .directory
            .symlink_metadata()
            .map_err(|error| error.to_string())?;
        if !metadata.file_type().is_dir()
            || identity(&metadata) != self.identity
            || !owned(&metadata, 0o700)
        {
            return Err("private mutation progress directory changed".to_string());
        }
        Ok(&self.directory)
    }

    pub(crate) fn complete(&mut self) -> Result<(), String> {
        self.poll()?;
        if self.files.is_empty() {
            return Err(
                "mutest wrote no progress records, so no mutation was evaluated".to_string(),
            );
        }
        for journal in self.files.values() {
            if !journal.partial.is_empty() {
                return Err("mutest ended with a partial progress record".to_string());
            }
            journal.progress.complete()?;
        }
        Ok(())
    }

    pub(crate) fn accept(&self) -> Result<(), String> {
        std::fs::remove_dir_all(self.inspect_directory()?)
            .map_err(|error| format!("cannot remove completed mutation progress: {error}"))
    }

    pub(crate) fn retained(&self) -> String {
        format!(
            "; mutation progress retained at {}",
            self.directory.display()
        )
    }
}

impl crate::exec::Watchdog for Watch {
    fn poll(&mut self) -> Result<(), String> {
        Watch::poll(self)
    }
    fn complete(&mut self) -> Result<(), String> {
        Watch::complete(self)
    }
}

fn journal_name<'a>(name: &'a str, nonce: &str) -> Result<(u32, &'a str), String> {
    let (pid, instance) = name
        .strip_prefix(nonce)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|rest| rest.strip_suffix(".jsonl"))
        .and_then(|rest| rest.split_once('-'))
        .ok_or("unexpected file in mutation progress directory")?;
    let pid = pid
        .parse::<u32>()
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or("invalid progress process ID")?;
    if !hex_id(instance) {
        return Err("invalid mutation progress instance ID".to_string());
    }
    Ok((pid, instance))
}

fn correlate(pid: u32, ticks: u64, exe: &str) -> Result<(), String> {
    let root = PathBuf::from(format!("/proc/{pid}"));
    let Some(actual_ticks) = process_ticks(std::fs::read_to_string(root.join("stat")))? else {
        return Ok(());
    };
    // Another start time: the writer ended, and the system gave its pid to another process.
    if actual_ticks != ticks {
        return Ok(());
    }
    checked_executable(std::fs::read_link(root.join("exe")), Path::new(exe))
}

fn checked_executable(actual: std::io::Result<PathBuf>, expected: &Path) -> Result<(), String> {
    match actual {
        Ok(actual) if actual == expected => Ok(()),
        Err(error) if gone(&error) => Ok(()),
        _ => Err("mutation progress executable identity changed".to_string()),
    }
}

fn process_ticks(stat: std::io::Result<String>) -> Result<Option<u64>, String> {
    match stat {
        Ok(text) => text
            .rsplit_once(')')
            .and_then(|(_, fields)| fields.split_whitespace().nth(19))
            .and_then(|ticks| ticks.parse().ok())
            .map(Some)
            .ok_or_else(|| "malformed process status".to_string()),
        Err(error) if gone(&error) => Ok(None),
        Err(error) => Err(format!("cannot read mutation process status: {error}")),
    }
}

/// The process ended: its directory is gone, or Linux says "no such process" (`ESRCH`) while the
/// process exits between the open and the read.
fn gone(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(ESRCH)
}

/// The Linux error number for a process that does not exist.
const ESRCH: i32 = 3;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gates::mutation::progress::{FILE_LIMIT, LINE_LIMIT};
    use serde_json::{Value, json};
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::Duration;

    const INSTANCE: &str = "0123456789abcdef0123456789abcdef";
    const OVERLONG: &str = "mutation progress record exceeds its byte limit";

    fn setup() -> (crate::testdir::Scratch, Watch, PathBuf) {
        let root = crate::testdir::make("mutation-watch");
        let watch = Watch::create(&root).unwrap();
        let file = watch.directory.join(format!(
            "{}-{}-{INSTANCE}.jsonl",
            watch.nonce,
            std::process::id()
        ));
        (root, watch, file)
    }

    fn append(watch: &Watch, file: &Path, seq: u64, event: &str, fields: Value) {
        // The instance the journal's name carries, as each harness of a run writes its own.
        let name = file.file_stem().unwrap().to_str().unwrap();
        let instance = name.rsplit('-').next().unwrap();
        let mut row = crate::gates::mutation::progress::tests::row(event, seq, 0, fields);
        let named = json!({"nonce": watch.nonce, "instance_id": instance});
        row.as_object_mut()
            .unwrap()
            .extend(named.as_object().unwrap().clone());
        let mut out = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(file)
            .unwrap();
        writeln!(out, "{row}").unwrap();
    }

    /// This process's start in clock ticks, field 22 of `/proc/self/stat`. It is read here, apart
    /// from `process_ticks`, so the tests of that function have something to compare with.
    fn own_ticks() -> u64 {
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        let fields = stat.rsplit_once(')').unwrap().1;
        fields.split_whitespace().nth(19).unwrap().parse().unwrap()
    }

    fn header(watch: &Watch, file: &Path) {
        header_at(watch, file, own_ticks());
    }

    /// The row a harness writes first, for this process as if it started at `ticks`.
    fn header_at(watch: &Watch, file: &Path, ticks: u64) {
        let exe = std::fs::read_link("/proc/self/exe").unwrap();
        let fields = json!({"pid":std::process::id(),
            "process_start":{"kind":"linux-proc-starttime","ticks":ticks},
            "exe":exe.to_str().unwrap(),"record_limit_bytes":16384,"file_limit_bytes":67_108_864});
        append(watch, file, 0, "header", fields);
    }

    /// A fresh watch whose journal holds its header.
    fn headed() -> (crate::testdir::Scratch, Watch, PathBuf) {
        let (root, watch, file) = setup();
        header(&watch, &file);
        (root, watch, file)
    }

    /// The terminal row of a harness that completed with `exit_code`.
    fn ended(watch: &Watch, file: &Path, seq: u64, exit_code: i32) {
        let end = json!({"status":"completed","exit_code":exit_code});
        append(watch, file, seq, "terminal", end);
    }

    /// The rows after the header of a harness that completed with `exit_code`.
    fn closed(watch: &Watch, file: &Path, exit_code: i32) {
        append(watch, file, 1, "phase", json!({"phase":"evaluation"}));
        ended(watch, file, 2, exit_code);
    }

    /// What `journal` makes of `file` now, which has to be `want`.
    fn reads(journal: &mut Journal, file: &Path, want: Result<(), &str>) {
        let read = journal.update(file, Instant::now());
        assert_eq!(read, want.map_err(str::to_string));
    }

    /// The watch refuses its next poll for a reason that holds `why`.
    fn refused(watch: &mut Watch, why: &str) {
        let error = watch.poll().unwrap_err();
        assert!(error.contains(why), "{error}");
    }

    /// A new owner-only file at `path`, open for writing.
    fn created(path: &Path) -> std::fs::File {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true).mode(0o600);
        options.open(path).unwrap()
    }

    /// The file at `path`, open for writing.
    fn written(path: &Path) -> std::fs::File {
        OpenOptions::new().write(true).open(path).unwrap()
    }

    /// Whether the watch's directory is still there once the watch is dropped.
    fn kept_after(watch: Watch) -> bool {
        let path = watch.directory.clone();
        drop(watch);
        path.exists()
    }

    #[test]
    fn replacing_a_private_directory_preserves_the_unaccepted_replacement() {
        let (root, watch, _) = setup();
        let metadata = watch.directory.symlink_metadata().unwrap();
        assert_eq!(watch.identity, (metadata.dev(), metadata.ino()));
        assert_eq!(
            watch.environment(),
            Ok([
                ("MUTEST_PROGRESS_DIR", watch.directory.display().to_string()),
                ("MUTEST_PROGRESS_NONCE", watch.nonce.clone()),
            ])
        );
        assert_eq!(
            watch.retained(),
            format!(
                "; mutation progress retained at {}",
                watch.directory.display()
            )
        );
        std::fs::rename(&watch.directory, root.join("original-progress")).unwrap();
        let gone = watch.inspect_directory().unwrap_err();
        assert!(gone.contains("No such file"), "{gone}");
        create_private(&watch.directory).unwrap();
        let marker = watch.directory.join("replacement-marker");
        std::fs::write(&marker, b"not accepted evidence").unwrap();
        let expected = Err("private mutation progress directory changed".into());
        assert_eq!(watch.inspect_directory().map(|_| ()), expected);
        assert_eq!(watch.accept(), expected);
        assert_eq!(std::fs::read(marker).unwrap(), b"not accepted evidence");
    }

    /// A directory the watch cannot empty, and a random source it cannot read, each say why.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not model a directory's permissions")]
    fn a_progress_directory_that_cannot_be_removed_is_kept_and_says_why() {
        let (_root, watch, _) = setup();
        let locked = watch.directory.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("held"), b"").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let refused = watch.accept().unwrap_err();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            refused.starts_with("cannot remove completed mutation progress"),
            "{refused}"
        );
        let unread = random_nonce(&watch.directory.join("no-device")).unwrap_err();
        assert!(
            unread.starts_with("cannot allocate mutation run identity"),
            "{unread}"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri's geteuid is always 1000, not the owner's")]
    fn non_utf8_paths_and_filenames_are_reported_without_panicking() {
        use std::os::unix::ffi::OsStringExt;
        let root = crate::testdir::make("watch-non-utf8");
        let name = std::ffi::OsString::from_vec(vec![b'p', 0xff]);
        let invalid_root = root.join(&name);
        std::fs::create_dir(&invalid_root).unwrap();
        let mut watch = Watch::create(&invalid_root).unwrap();
        assert_eq!(
            watch.environment(),
            Err("mutation progress path is not UTF-8".into())
        );
        created(&watch.directory.join(name));
        assert_eq!(
            watch.poll(),
            Err("non-UTF-8 mutation progress filename".into())
        );
    }

    #[test]
    fn journal_names_enforce_pid_and_lowercase_identity_boundaries() {
        assert_eq!(
            journal_name(&format!("run-1-{INSTANCE}.jsonl"), "run"),
            Ok((1, INSTANCE))
        );
        assert_eq!(
            journal_name(&format!("run-{}-{INSTANCE}.jsonl", u32::MAX), "run"),
            Ok((u32::MAX, INSTANCE))
        );
        for pid in ["0", "-1", "4294967296", ""] {
            assert_eq!(
                journal_name(&format!("run-{pid}-{INSTANCE}.jsonl"), "run"),
                Err("invalid progress process ID".into())
            );
        }
        for instance in [
            INSTANCE.get(..31).unwrap().to_owned(),
            format!("{INSTANCE}0"),
            INSTANCE.to_ascii_uppercase(),
            "g123456789abcdef0123456789abcdef".into(),
        ] {
            assert_eq!(
                journal_name(&format!("run-1-{instance}.jsonl"), "run"),
                Err("invalid mutation progress instance ID".into())
            );
        }
    }

    #[test]
    fn executable_identity_distinguishes_a_gone_process_from_unreadable_metadata() {
        let expected = Path::new("/bin/fixture");
        assert_eq!(checked_executable(Ok(expected.into()), expected), Ok(()));
        assert_eq!(
            checked_executable(Ok(PathBuf::from("/other")), expected),
            Err("mutation progress executable identity changed".into())
        );
        for ended in [
            std::io::ErrorKind::NotFound.into(),
            std::io::Error::from_raw_os_error(3),
        ] {
            assert_eq!(checked_executable(Err(ended), expected), Ok(()));
        }
        assert_eq!(
            checked_executable(Err(std::io::ErrorKind::PermissionDenied.into()), expected),
            Err("mutation progress executable identity changed".into())
        );
    }

    #[test]
    fn a_pid_another_process_holds_now_names_a_writer_that_ended() {
        assert_eq!(
            correlate(std::process::id(), 0, "/wrong/executable"),
            Ok(())
        );
        assert!(journal_name("bad.jsonl", "0123456789abcdef0123456789abcdef").is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri's geteuid is always 1000, not the owner's")]
    fn an_existing_private_directory_is_not_reused() {
        let (_root, watch, _) = setup();
        assert!(
            create_private(&watch.directory)
                .unwrap_err()
                .starts_with("cannot create private mutation progress directory:")
        );
        assert!(watch.inspect_directory().is_ok());
    }

    #[test]
    fn progress_roots_cannot_escape_through_a_symlink() {
        let root = crate::testdir::make("watch-root-escape");
        let outside = crate::testdir::make("watch-outside");
        std::fs::create_dir(root.join("target")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("target/test-scratch")).unwrap();
        let result = Watch::create(&root).err();
        assert_eq!(
            result.as_deref(),
            Some("mutation progress directory escapes the project")
        );
    }

    /// One harness's whole journal, as mutest writes it for a test binary that it ran to the end.
    fn finished(watch: &Watch, file: &Path) {
        header(watch, file);
        closed(watch, file, 0);
    }

    #[test]
    fn unreadable_and_malformed_process_status_cannot_claim_a_dead_child() {
        assert_eq!(
            process_ticks(Ok("not a process stat".into())),
            Err("malformed process status".into())
        );
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "fixture refusal");
        assert_eq!(
            process_ticks(Err(error)),
            Err("cannot read mutation process status: fixture refusal".into())
        );
        let exiting = std::io::Error::from_raw_os_error(3);
        assert_eq!(
            process_ticks(Err(exiting)),
            Ok(None),
            "a process that exits as it is read"
        );
    }

    /// `waitid` with `NOWAIT` makes the child a zombie deterministically, with no polling.
    #[test]
    #[cfg_attr(miri, ignore = "Miri cannot start a process")]
    fn an_exited_unreaped_process_can_finish_its_journal() {
        use rustix::process::{Pid, WaitId, WaitIdOptions};
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let unreaped = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
        rustix::process::waitid(WaitId::Pid(Pid::from_child(&child)), unreaped).unwrap();
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id()));
        let result = process_ticks(stat)
            .and_then(|ticks| ticks.ok_or_else(|| "fixture child lost its status".to_string()))
            .and_then(|ticks| correlate(child.id(), ticks, "/fixture/exited"));
        let cleanup = child.kill();
        let status = child.wait();
        cleanup.unwrap();
        assert!(status.unwrap().success());
        assert_eq!(result, Ok(()));
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "Miri answers a read of `/proc/<pid>/exe` with not found"
    )]
    fn malformed_executable_identity_is_refused_but_an_exited_process_can_be_read() {
        assert_eq!(
            correlate(std::process::id(), own_ticks(), "/wrong/executable"),
            Err("mutation progress executable identity changed".into())
        );
        assert_eq!(correlate(u32::MAX, 1, "/gone"), Ok(()));
    }

    /// Miri cannot open a file with `O_NONBLOCK`, so these run outside it.
    #[cfg(not(miri))]
    mod journals {
        use super::*;

        #[test]
        fn watchdog_dispatch_correlates_a_header_and_takes_one_whose_pid_another_holds_now() {
            let (_root, mut watch, file) = headed();
            let journal = Journal::open(&file, &watch.nonce).unwrap();
            assert!(!journal.correlated);
            assert_eq!(crate::exec::Watchdog::poll(&mut watch), Ok(()));
            let name = file.file_name().unwrap().to_str().unwrap();
            let observed = watch.files.get(name).unwrap();
            assert!(observed.correlated);
            let observed_header = observed.progress.header().unwrap();
            assert_eq!(observed_header.pid, std::process::id());
            assert_eq!(observed_header.instance_id, INSTANCE);
            assert_eq!(crate::exec::Watchdog::poll(&mut watch), Ok(()));
            closed(&watch, &file, 0);
            assert_eq!(crate::exec::Watchdog::complete(&mut watch), Ok(()));
            assert_eq!(crate::exec::Watchdog::complete(&mut watch), Ok(()));
            let (_other, mut moved_on, file) = setup();
            header_at(&moved_on, &file, 0);
            ended(&moved_on, &file, 1, 0);
            let watchdog: &mut dyn crate::exec::Watchdog = &mut moved_on;
            assert_eq!(watchdog.poll(), Ok(()));
            assert_eq!(watchdog.complete(), Ok(()));
        }

        /// Appends `bytes` to the journal at `file`.
        fn appended(file: &Path, bytes: &[u8]) {
            let mut journal = OpenOptions::new().append(true).open(file).unwrap();
            journal.write_all(bytes).unwrap();
        }

        /// Each case says whether the watch reads the journal once before the change.
        #[test]
        fn each_change_to_a_journal_or_its_directory_is_refused_by_the_next_poll() {
            use crate::setup::testing::set_mode;
            let changed = "mutation progress was replaced, truncated, or exceeded its bound";
            let removed = "mutation progress file was removed during execution";
            for (change, observed, want) in [
                ("bytes", true, "mutation progress is not UTF-8"),
                ("truncate", true, changed),
                ("permissions", true, changed),
                ("hard-link", true, changed),
                ("oversized", true, changed),
                ("removed", true, removed),
                ("replaced", true, "replaced"),
                (
                    "grown",
                    false,
                    "mutation progress grew after its terminal row",
                ),
                ("readable by others", false, "owner-only"),
                ("renamed", false, "filename does not match"),
                (
                    "directory",
                    false,
                    "private mutation progress directory changed",
                ),
                ("symlink", false, ""),
            ] {
                let (root, mut watch, file) = headed();
                if observed {
                    assert_eq!(watch.poll(), Ok(()), "{change}");
                }
                match change {
                    "bytes" => appended(&file, &[0xff, b'\n']),
                    "truncate" => written(&file).set_len(0).unwrap(),
                    "permissions" => set_mode(&file, 0o640),
                    "hard-link" => std::fs::hard_link(&file, root.join("linked-progress")).unwrap(),
                    "oversized" => written(&file).set_len(FILE_LIMIT + 1).unwrap(),
                    "removed" => std::fs::remove_file(&file).unwrap(),
                    "replaced" => {
                        std::fs::remove_file(&file).unwrap();
                        assert_eq!(watch.poll(), Err(removed.into()));
                        header(&watch, &file);
                    }
                    "grown" => {
                        closed(&watch, &file, 0);
                        assert_eq!(watch.poll(), Ok(()));
                        assert_eq!(watch.poll(), Ok(()));
                        append(&watch, &file, 3, "phase", json!({"phase":"evaluation"}));
                    }
                    "readable by others" => set_mode(&file, 0o644),
                    "renamed" => {
                        let renamed = format!("{}-1-{INSTANCE}.jsonl", watch.nonce);
                        std::fs::rename(&file, watch.directory.join(renamed)).unwrap();
                    }
                    "directory" => set_mode(&watch.directory, 0o755),
                    _ => {
                        let target = watch.directory.join("other");
                        std::fs::rename(&file, &target).unwrap();
                        std::os::unix::fs::symlink(&target, &file).unwrap();
                        assert!(Journal::open(&file, &watch.nonce).is_err());
                    }
                }
                let error = watch.poll().unwrap_err();
                assert!(error.contains(want), "{change}: {error}");
            }
        }

        #[test]
        fn journal_size_limit_accepts_the_boundary_at_an_existing_read_offset() {
            use std::io::{Seek, SeekFrom};
            let (_root, watch, file) = headed();
            let mut journal = Journal::open(&file, &watch.nonce).unwrap();
            journal.update(&file, Instant::now()).unwrap();
            let writer = written(&file);
            writer.set_len(FILE_LIMIT).unwrap();
            // Model an already consumed prefix without allocating or reading 64 MiB.
            journal
                .file
                .as_mut()
                .unwrap()
                .seek(SeekFrom::End(0))
                .unwrap();
            journal.read = FILE_LIMIT;
            reads(&mut journal, &file, Ok(()));
            writer.set_len(FILE_LIMIT + 1).unwrap();
            let changed = "mutation progress was replaced, truncated, or exceeded its bound";
            reads(&mut journal, &file, Err(changed));
            std::fs::remove_file(&file).unwrap();
            let gone = journal.update(&file, Instant::now()).unwrap_err();
            assert!(gone.contains("No such file"), "{gone}");
        }

        #[test]
        fn a_partial_record_can_reach_but_not_cross_its_last_accepted_byte() {
            let (_root, watch, file) = setup();
            let mut writer = created(&file);
            let partial = vec![b' '; LINE_LIMIT - 1];
            writer.write_all(&partial).unwrap();
            let mut journal = Journal::open(&file, &watch.nonce).unwrap();
            reads(&mut journal, &file, Ok(()));
            assert_eq!(journal.partial, partial);
            writer.write_all(b" ").unwrap();
            reads(&mut journal, &file, Err(OVERLONG));
        }

        /// Only a journal whose harness wrote its terminal row completes a run, and only a
        /// completed run's journals are removed.
        #[test]
        fn only_a_current_completed_record_completes_a_run_and_is_removed_after_use() {
            for (case, want) in [
                (
                    "missing",
                    Err("mutest wrote no progress records, so no mutation was evaluated"),
                ),
                ("incomplete", Err("missing completed terminal event")),
                (
                    "partial",
                    Err("mutest ended with a partial progress record"),
                ),
                ("completed", Ok(())),
            ] {
                let (_root, mut watch, file) = setup();
                if case != "missing" {
                    header(&watch, &file);
                }
                match case {
                    "partial" => appended(&file, b"{"),
                    "completed" => closed(&watch, &file, 2),
                    _ => {}
                }
                assert_eq!(watch.complete(), want.map_err(str::to_string), "{case}");
                if want.is_ok() {
                    watch.accept().unwrap();
                }
                assert_eq!(kept_after(watch), want.is_err(), "{case}");
            }
        }

        #[test]
        fn a_run_has_more_finished_test_binaries_than_journals_open_at_once() {
            let (_root, mut watch, _) = setup();
            let pid = std::process::id();
            let mut names = Vec::new();
            for i in 0..=FILES_LIMIT {
                let name = format!("{}-{pid}-{i:032x}.jsonl", watch.nonce);
                finished(&watch, &watch.directory.join(&name));
                names.push(name);
            }
            assert_eq!(watch.poll(), Ok(()));
            assert_eq!(
                watch.files.keys().collect::<Vec<_>>(),
                Vec::from_iter(&names)
            );
            assert!(watch.files.values().all(|it| it.file.is_none()));
            assert_eq!(watch.complete(), Ok(()));
        }

        #[test]
        fn too_many_journals_and_overlong_records_are_refused() {
            let (_root, mut watch, _) = setup();
            for i in 0..=FILES_LIMIT {
                let file = watch
                    .directory
                    .join(format!("{}-1-{i:032x}.jsonl", watch.nonce));
                created(&file);
            }
            let refused = format!(
                "too many mutation progress files: {FILES_LIMIT} test binaries run at once"
            );
            assert_eq!(watch.poll(), Err(refused));
            let (_other, watch, file) = setup();
            created(&file).write_all(&vec![b'x'; LINE_LIMIT]).unwrap();
            let mut journal = Journal::open(&file, &watch.nonce).unwrap();
            reads(&mut journal, &file, Err(OVERLONG));
            assert!(journal_name(&format!("{}-1-bad.jsonl", watch.nonce), &watch.nonce).is_err());
        }

        #[test]
        fn active_test_deadlines_do_not_wait_for_the_outer_build_limit() {
            let (_root, mut watch, file) = headed();
            append(&watch, &file, 1, "phase", json!({"phase":"evaluation"}));
            append(
                &watch,
                &file,
                2,
                "test_start",
                json!({"phase":"evaluation","invocation_id":7,
                "test_name":"stalled test","mutation_ids":[3],"strategy":"isolated","execution_timeout_ms":100,
                "startup_timeout_ms":5000,"cleanup_timeout_ms":10000,"report_timeout_ms":1000,"join_timeout_ms":1000}),
            );
            watch.poll().unwrap();
            watch.started = Instant::now().checked_sub(Duration::from_secs(20)).unwrap();
            refused(&mut watch, "invocation 7 exceeded");
        }
    }
}
