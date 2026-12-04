//! One row of a progress journal, read field by field into the event it records.

use serde::Deserialize;

use super::{Event, HeaderEvent, InvocationStart, Phase, ProcessStart, Strategy, require};

/// A progress row: the fields it was read from, and the event they make.
pub(super) struct Row {
    pub(super) wire: WireRow,
    pub(super) event: Event,
}

impl Row {
    #[inline(never)]
    pub(super) fn parse(line: &str) -> Result<Self, String> {
        require(
            line.trim_start().starts_with('{'),
            "expected a progress object",
        )?;
        let mut wire: WireRow = serde_json::from_str(line).map_err(|error| error.to_string())?;
        let event = wire.take_event()?;
        if let Some(field) = wire.unused_field() {
            return Err(format!("unknown field `{field}`"));
        }
        Ok(Self { wire, event })
    }
}

// A present null must not become an absent field, including on the wrong event variant.
#[derive(Default)]
enum Field<T> {
    #[default]
    Missing,
    Present(T),
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Field<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::Present)
    }
}

impl<T> Field<T> {
    fn take(&mut self, name: &str) -> Result<T, String> {
        match std::mem::take(self) {
            Self::Present(value) => Ok(value),
            Self::Missing => Err(missing_field(name)),
        }
    }

    fn is_present(&self) -> bool {
        matches!(self, Self::Present(_))
    }
}

#[cold]
#[inline(never)]
fn missing_field(name: &str) -> String {
    format!("missing field `{name}`")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WireRow {
    pub(super) schema: String,
    pub(super) version: u32,
    pub(super) nonce: String,
    pub(super) instance_id: String,
    pub(super) seq: u64,
    pub(super) elapsed_ms: u64,
    event: String,
    #[serde(default)]
    pid: Field<u32>,
    #[serde(default)]
    process_start: Field<ProcessStart>,
    #[serde(default)]
    exe: Field<String>,
    #[serde(default)]
    record_limit_bytes: Field<u64>,
    #[serde(default)]
    file_limit_bytes: Field<u64>,
    #[serde(default)]
    phase: Field<Phase>,
    #[serde(default)]
    invocation_id: Field<u64>,
    #[serde(default)]
    test_name: Field<String>,
    #[serde(default)]
    mutation_ids: Field<Vec<u64>>,
    #[serde(default)]
    strategy: Field<Strategy>,
    #[serde(default)]
    execution_timeout_ms: Field<Option<u64>>,
    #[serde(default)]
    startup_timeout_ms: Field<u64>,
    #[serde(default)]
    cleanup_timeout_ms: Field<u64>,
    #[serde(default)]
    report_timeout_ms: Field<u64>,
    #[serde(default)]
    join_timeout_ms: Field<u64>,
    #[serde(default)]
    result: Field<String>,
    #[serde(default)]
    cleanup: Field<String>,
    #[serde(default)]
    status: Field<String>,
    #[serde(default)]
    exit_code: Field<i64>,
}

impl WireRow {
    #[inline(never)]
    fn take_event(&mut self) -> Result<Event, String> {
        Ok(match self.event.as_str() {
            "header" => Event::Header(HeaderEvent {
                pid: self.pid.take("pid")?,
                process_start: self.process_start.take("process_start")?,
                exe: self.exe.take("exe")?,
                record_limit_bytes: self.record_limit_bytes.take("record_limit_bytes")?,
                file_limit_bytes: self.file_limit_bytes.take("file_limit_bytes")?,
            }),
            "phase" => Event::Phase {
                phase: self.phase.take("phase")?,
            },
            "test_start" => Event::TestStart(InvocationStart {
                phase: self.phase.take("phase")?,
                invocation_id: self.invocation_id.take("invocation_id")?,
                test_name: self.test_name.take("test_name")?,
                mutation_ids: self.mutation_ids.take("mutation_ids")?,
                strategy: self.strategy.take("strategy")?,
                execution_timeout_ms: self.execution_timeout_ms.take("execution_timeout_ms")?,
                startup_timeout_ms: self.startup_timeout_ms.take("startup_timeout_ms")?,
                cleanup_timeout_ms: self.cleanup_timeout_ms.take("cleanup_timeout_ms")?,
                report_timeout_ms: self.report_timeout_ms.take("report_timeout_ms")?,
                join_timeout_ms: self.join_timeout_ms.take("join_timeout_ms")?,
            }),
            "test_end" => Event::TestEnd {
                invocation_id: self.invocation_id.take("invocation_id")?,
                result: self.result.take("result")?,
                cleanup: self.cleanup.take("cleanup")?,
            },
            "terminal" => Event::Terminal {
                status: self.status.take("status")?,
                exit_code: self.exit_code.take("exit_code")?,
            },
            other => return Err(format!("unknown variant `{other}`")),
        })
    }

    fn unused_field(&self) -> Option<&'static str> {
        [
            ("pid", self.pid.is_present()),
            ("process_start", self.process_start.is_present()),
            ("exe", self.exe.is_present()),
            ("record_limit_bytes", self.record_limit_bytes.is_present()),
            ("file_limit_bytes", self.file_limit_bytes.is_present()),
            ("phase", self.phase.is_present()),
            ("invocation_id", self.invocation_id.is_present()),
            ("test_name", self.test_name.is_present()),
            ("mutation_ids", self.mutation_ids.is_present()),
            ("strategy", self.strategy.is_present()),
            (
                "execution_timeout_ms",
                self.execution_timeout_ms.is_present(),
            ),
            ("startup_timeout_ms", self.startup_timeout_ms.is_present()),
            ("cleanup_timeout_ms", self.cleanup_timeout_ms.is_present()),
            ("report_timeout_ms", self.report_timeout_ms.is_present()),
            ("join_timeout_ms", self.join_timeout_ms.is_present()),
            ("result", self.result.is_present()),
            ("cleanup", self.cleanup.is_present()),
            ("status", self.status.is_present()),
            ("exit_code", self.exit_code.is_present()),
        ]
        .into_iter()
        .find_map(|(name, present)| present.then_some(name))
    }
}
