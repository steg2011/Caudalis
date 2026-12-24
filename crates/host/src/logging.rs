use std::fmt::{self, Write as _};
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber, warn};

use crate::Clock;

/// Writes each event as one line to the standard output (spec 009, A11). Spans are not used.
struct Lines {
    clock: Arc<dyn Clock>,
    program: String,
    level: Level,
    spans: AtomicU64,
}

/// Starts to log everything of this level or more important. The level is that of the
/// variable `CAUDALIS_LOG`, or `info`. `program` is in every line, for instance `node-a1`, so that
/// the lines of many machines can be put together (spec 016, A6).
pub fn start_logging(clock: Arc<dyn Clock>, program: String) {
    let wanted = std::env::var("CAUDALIS_LOG").ok();
    let level = wanted.as_ref().and_then(|level| level.parse().ok());
    let lines = Lines {
        clock,
        program,
        level: level.unwrap_or(Level::INFO),
        spans: AtomicU64::new(1),
    };
    // It fails only if something logs already, and that is as good.
    let _ = tracing::subscriber::set_global_default(lines);
    if let (Some(wanted), None) = (wanted, level) {
        warn!(wanted, "CAUDALIS_LOG is not a level, so it is info");
    }
}

impl Subscriber for Lines {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        // Libraries only when something is wrong.
        let ours = metadata.target().starts_with("caudalis");
        *metadata.level() <= if ours { self.level } else { Level::WARN }
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.spans.fetch_add(1, Ordering::Relaxed).max(1))
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let line = line(self.clock.now().wall.as_millis(), &self.program, event);
        // Nobody reads it. There is nobody to tell.
        let _ = std::io::stdout().lock().write_all(line.as_bytes());
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

fn line(at_ms: u64, program: &str, event: &Event<'_>) -> String {
    let metadata = event.metadata();
    let mut line = format!(
        "at_ms={at_ms} program={program} level={} target={}",
        metadata.level().as_str().to_ascii_lowercase(),
        metadata.target()
    );
    event.record(&mut Words(&mut line));
    line.push('\n');
    line
}

/// Appends fields as `key=value`.
struct Words<'a>(&'a mut String);

impl Visit for Words<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        let _ = write!(self.0, " {}=", field.name());
        let plain = |c: char| c.is_ascii_graphic() && c != '"' && c != '=';
        if !value.is_empty() && value.chars().all(plain) {
            self.0.push_str(value);
        } else {
            // Quoted, with line breaks escaped: a value cannot pretend to be another line.
            let _ = write!(self.0, "{value:?}");
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.record_str(field, &format!("{value:?}"));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Mutex;

    use tracing::{info, warn};

    use super::*;

    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Vec<String>>>);

    impl Subscriber for Kept {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            self.0.lock().unwrap().push(line(7, "node-a1", event));
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    #[test]
    fn an_event_is_one_line_whatever_is_in_it() {
        let kept = Kept::default();
        tracing::subscriber::with_default(kept.clone(), || {
            let device = "s1";
            info!(%device, epoch = 5, "command issued");
            warn!(text = "a\nlevel=error b=\"c\"", empty = "", "odd");
        });
        let lines = kept.0.lock().unwrap();
        let target = module_path!();
        assert_eq!(
            lines[0],
            format!(
                "at_ms=7 program=node-a1 level=info target={target} message=\"command issued\" device=s1 epoch=5\n"
            )
        );
        assert_eq!(
            lines[1],
            format!(
                "at_ms=7 program=node-a1 level=warn target={target} message=odd text=\"a\\nlevel=error b=\\\"c\\\"\" empty=\"\"\n"
            )
        );
    }
}
