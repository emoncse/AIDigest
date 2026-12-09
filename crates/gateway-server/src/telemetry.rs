//! Tracing setup.
//!
//! Under systemd, standard output goes to the journal. Each line then starts
//! with its syslog priority (`<3>` for an error), which journald keeps as the
//! entry's priority and removes from the text, and has no timestamp or colours
//! of its own: journald adds the time, and stores a line with escape codes in
//! it as binary data.

use std::io::IsTerminal;

use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::FmtContext;
use tracing_subscriber::fmt::format::{self, FormatEvent, FormatFields, Writer};
use tracing_subscriber::registry::LookupSpan;

use crate::config::LogFormat;

const DEFAULT_FILTER: &str = "info,sqlx=warn,hyper=warn,h2=warn,rustls=warn";

/// Installs the global subscriber. `RUST_LOG` overrides the default filter,
/// e.g. `RUST_LOG=gateway_server=debug,info`. Safe to call more than once;
/// only the first call takes effect.
pub fn init(format: LogFormat) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let journal = logs_to_journal();
    let builder =
        tracing_subscriber::fmt().with_env_filter(filter).with_ansi(!journal && std::io::stdout().is_terminal());
    let json = || format::format().json().flatten_event(true).with_current_span(true);
    let _ = match (format, journal) {
        (LogFormat::Json, false) => builder.json().event_format(json()).try_init(),
        (LogFormat::Json, true) => builder.json().event_format(Journal(json())).try_init(),
        (LogFormat::Pretty, false) => builder.compact().try_init(),
        (LogFormat::Pretty, true) => {
            builder.event_format(Journal(format::format().compact().without_time())).try_init()
        }
    };
}

/// Puts the event's syslog priority in front of what `F` writes.
struct Journal<F>(F);

impl<S, N, F> FormatEvent<S, N> for Journal<F>
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
    F: FormatEvent<S, N>,
{
    fn format_event(
        &self,
        context: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> std::fmt::Result {
        write!(writer, "<{}>", priority(*event.metadata().level()))?;
        self.0.format_event(context, writer, event)
    }
}

/// The syslog(3) priority for a level: err, warning, info, debug.
fn priority(level: Level) -> u8 {
    match level {
        Level::ERROR => 3,
        Level::WARN => 4,
        Level::INFO => 6,
        Level::DEBUG | Level::TRACE => 7,
    }
}

/// Prints a failure that the log cannot carry, because it happened before the
/// subscriber was installed. In the journal it gets the error priority, so
/// that `journalctl -p err` shows why the service did not start.
pub fn print_error(message: &str) {
    let priority = if errors_to_journal() { "<3>" } else { "" };
    eprintln!("{priority}{message}");
}

/// Whether the log (standard output) goes to the journal.
#[cfg(unix)]
pub fn logs_to_journal() -> bool {
    use std::os::fd::AsFd;
    is_journal(std::io::stdout().as_fd())
}

#[cfg(unix)]
fn errors_to_journal() -> bool {
    use std::os::fd::AsFd;
    is_journal(std::io::stderr().as_fd())
}

/// Whether `stream` is the journal stream that systemd names in
/// `JOURNAL_STREAM`. A process that inherited the variable but writes
/// somewhere else does not match.
#[cfg(unix)]
fn is_journal(stream: std::os::fd::BorrowedFd<'_>) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Some(variable) = std::env::var_os("JOURNAL_STREAM") else {
        return false;
    };
    let Ok(stream) = stream.try_clone_to_owned() else {
        return false;
    };
    let Ok(metadata) = std::fs::File::from(stream).metadata() else {
        return false;
    };
    variable.to_str().is_some_and(|variable| names_stream(variable, metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
pub fn logs_to_journal() -> bool {
    false
}

#[cfg(not(unix))]
fn errors_to_journal() -> bool {
    false
}

/// Whether a `JOURNAL_STREAM` value, `device:inode`, names this file.
fn names_stream(variable: &str, device: u64, inode: u64) -> bool {
    variable.split_once(':').is_some_and(|(d, i)| d.parse() == Ok(device) && i.parse() == Ok(inode))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::MakeWriter;

    use super::*;

    /// Captures what a subscriber writes.
    #[derive(Clone, Default)]
    struct Output(Arc<Mutex<Vec<u8>>>);

    impl Output {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl std::io::Write for Output {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Output {
        type Writer = Self;

        fn make_writer(&'a self) -> Self {
            self.clone()
        }
    }

    #[test]
    fn journal_lines_start_with_their_priority() {
        let output = Output::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(output.clone())
            .with_max_level(Level::TRACE)
            .with_ansi(false)
            .event_format(Journal(format::format().compact().without_time()))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!("broken");
            tracing::warn!(attempts = 3, "slow");
            tracing::info!("listening");
            tracing::debug!("details");
        });

        let text = output.text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        for (line, (prefix, message)) in
            lines.iter().zip([("<3>", "broken"), ("<4>", "slow"), ("<6>", "listening"), ("<7>", "details")])
        {
            assert!(line.starts_with(prefix) && line.contains(message), "{line}");
        }
        assert!(lines[1].contains("attempts=3"), "{}", lines[1]);
        assert!(!text.contains('\u{1b}'), "no colour codes: {text:?}");
    }

    #[test]
    fn journal_json_is_still_json_after_the_priority() {
        let output = Output::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_writer(output.clone())
            .event_format(Journal(format::format().json().flatten_event(true)))
            .finish();
        tracing::subscriber::with_default(subscriber, || tracing::warn!(attempts = 3, "slow"));

        let text = output.text();
        let json = text.strip_prefix("<4>").unwrap_or_else(|| panic!("no priority: {text}"));
        let event: serde_json::Value = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!((&event["message"], &event["attempts"]), (&serde_json::json!("slow"), &serde_json::json!(3)));
    }

    #[test]
    fn the_journal_stream_must_be_this_file() {
        assert!(names_stream("8:12345", 8, 12345));
        assert!(!names_stream("8:12345", 8, 12346));
        assert!(!names_stream("9:12345", 8, 12345));
        assert!(!names_stream("8", 8, 12345));
        assert!(!names_stream("", 0, 0));
    }
}
