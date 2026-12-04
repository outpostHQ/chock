//! The commands `chock init --global` runs that download: rustup and git, tried again when the
//! network rather than the request fails them.

use crate::exec::{ExecError, Output, Stage, Start, Starter};
use std::time::Duration;

/// The waits before each new try: a link that drops for a moment is back within them.
pub const PAUSES: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(30)];
/// How many times a run is tried: once, then once after each of `PAUSES`.
const TRIES: usize = PAUSES.len() + 1;

/// What rustup, git and cargo print, in lower case, when a connection failed.
const OFFLINE: [&str; 6] = [
    "timed out",
    "error sending request",
    "could not resolve",
    "failed to connect",
    "connection reset",
    "network is unreachable",
];

/// `start`, but a run the network failed is tried again after each of `PAUSES`; one the network
/// fails each time is an `Offline` error that says what to check.
#[expect(
    clippy::print_stdout,
    reason = "the waiting line is progress the user must see before the pause starts"
)]
pub fn patiently<'a>(start: Start<'a>, wait: &'a dyn Fn(Duration)) -> Box<Starter<'a>> {
    Box::new(move |program, args, cwd, env| {
        let mut out = start(program, args, cwd, env)?;
        for (tried, pause) in (2..).zip(PAUSES) {
            if !offline(&out) {
                return Ok(out);
            }
            println!(
                "  waiting   `{program}` could not reach the network; try {tried} of {} in {} s",
                TRIES,
                pause.as_secs()
            );
            wait(pause);
            out = start(program, args, cwd, env)?;
        }
        if offline(&out) {
            Err(ExecError {
                program: program.to_string(),
                stage: Stage::Offline,
                reason: format!(
                    "`{program} {}` failed {} times: {}; check the connection, a VPN or a proxy, \
                     then run `chock init --global` again, which keeps what is installed",
                    args.join(" "),
                    TRIES,
                    out.why_it_failed()
                ),
                printed: None,
            })
        } else {
            Ok(out)
        }
    })
}

/// Whether a run failed and says that a connection failed.
fn offline(out: &Output) -> bool {
    let said = out.stderr.to_ascii_lowercase();
    !out.success() && OFFLINE.iter().any(|text| said.contains(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::Path;

    const TIMED_OUT: &str = "error: could not download file from 'https://static.rust-lang.org/\
        dist/2026-10-17/channel-rust-nightly.toml': error sending request: connection error: \
        timed out\n";

    fn output(code: i32, stderr: &str) -> Output {
        Output::of(Some(code), "", stderr)
    }

    /// Runs `patiently` against answers given in turn, and returns its result, the pauses it
    /// waited and how many runs it started.
    fn tried(
        answers: &[Result<Output, ExecError>],
    ) -> (Result<Output, ExecError>, Vec<u64>, usize) {
        let runs = RefCell::new(0);
        let waited = RefCell::new(Vec::new());
        let start = |_: &str, _: &[&str], _: &Path, _: &[(&str, &str)]| {
            let at = runs.replace_with(|n| usize::saturating_add(*n, 1));
            answers.get(at).unwrap().clone()
        };
        let wait = |pause: Duration| waited.borrow_mut().push(pause.as_secs());
        let args = ["toolchain", "install", "nightly-2026-10-17"];
        let done = patiently(&start, &wait)("rustup", &args, Path::new("."), &[]);
        (done, waited.into_inner(), runs.into_inner())
    }

    /// A run that passes, fails for another reason or cannot start is started once; one the network
    /// fails is tried again after each pause, until it passes or cannot start.
    #[test]
    fn a_run_is_tried_again_only_while_the_network_fails_it() {
        let passed = output(0, "");
        let refused = output(
            1,
            "error: toolchain 'nightly-1900-01-01' is not installable\n",
        );
        let missing = ExecError::of("rustup", Stage::Spawn, "not found");
        let timed_out = || Ok(output(1, TIMED_OUT));
        let late = vec![timed_out(), timed_out(), Ok(passed.clone())];
        let cases = [
            (
                "passes",
                vec![Ok(passed.clone())],
                Ok(passed.clone()),
                vec![],
                1,
            ),
            ("refused", vec![Ok(refused.clone())], Ok(refused), vec![], 1),
            ("passes late", late, Ok(passed), vec![10, 30], 3),
            (
                "absent",
                vec![Err(missing.clone())],
                Err(missing.clone()),
                vec![],
                1,
            ),
            (
                "absent late",
                vec![timed_out(), Err(missing.clone())],
                Err(missing),
                vec![10],
                2,
            ),
        ];
        for (case, answers, done, waited, runs) in cases {
            assert_eq!(tried(&answers), (done, waited, runs), "{case}");
        }
    }

    #[test]
    fn a_run_the_network_fails_each_time_says_so_and_what_to_check() {
        let answers = [
            Ok(output(1, TIMED_OUT)),
            Ok(output(
                1,
                "fatal: unable to access: Could not resolve host: github.com\n",
            )),
            Ok(output(128, TIMED_OUT)),
        ];
        let reason = format!(
            "`rustup toolchain install nightly-2026-10-17` failed 3 times: {}; check the \
             connection, a VPN or a proxy, then run `chock init --global` again, which keeps what \
             is installed",
            TIMED_OUT.trim_end()
        );
        let failed = ExecError {
            program: "rustup".to_string(),
            stage: Stage::Offline,
            reason,
            printed: None,
        };
        assert_eq!(tried(&answers), (Err(failed.clone()), vec![10, 30], 3));
        assert_eq!(
            failed.to_string(),
            format!("could not reach the network for rustup: {}", failed.reason)
        );
    }
}
