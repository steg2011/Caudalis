use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;
use std::time::Duration;

use caudalis_proto::{Now, Uptime};
use tracing::warn;

use crate::{TlsError, expires_at, utc};

/// A page of numbers about a program, in the text format of Prometheus (spec 016).
///
/// Labels are for the few things that a configuration names. Never for signs, plans or field
/// processors, of which there are thousands.
#[derive(Clone, Debug, Default)]
pub struct Metrics(String);

impl Metrics {
    /// A number that goes up and down. Call it once for each name.
    pub fn gauge(&mut self, name: &'static str, help: &str) -> Numbers<'_> {
        self.family(name, help, "gauge")
    }

    /// A number that only grows while the program runs. Its name ends with `_total`.
    pub fn counter(&mut self, name: &'static str, help: &str) -> Numbers<'_> {
        self.family(name, help, "counter")
    }

    /// How long something took each time.
    pub fn times(&mut self, name: &'static str, help: &str, times: &Times) {
        let text = &mut self.family(name, help, "histogram").text.0;
        let mut below = 0;
        for (bound, count) in BOUNDS.iter().zip(&times.counts) {
            below += count;
            let bound = seconds(Duration::from_millis(*bound));
            let _ = writeln!(text, "{name}_bucket{{le=\"{bound}\"}} {below}");
        }
        let (all, sum) = (times.count, seconds(times.sum));
        let _ = writeln!(
            text,
            "{name}_bucket{{le=\"+Inf\"}} {all}\n{name}_sum {sum}\n{name}_count {all}"
        );
    }

    fn family(&mut self, name: &'static str, help: &str, kind: &str) -> Numbers<'_> {
        let help = help.replace('\\', "\\\\").replace('\n', "\\n");
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
        Numbers { text: self, name }
    }

    /// Adds the lines of another page. No name may be in both.
    pub fn append(&mut self, other: &Self) {
        self.0.push_str(&other.0);
    }

    /// The page.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The numbers with one name.
pub struct Numbers<'a> {
    text: &'a mut Metrics,
    name: &'static str,
}

impl Numbers<'_> {
    /// Adds one. The labels are names and values.
    pub fn add(&mut self, labels: &[(&'static str, &str)], value: u64) -> &mut Self {
        self.line(labels, &value.to_string())
    }

    /// Adds yes, which is 1, or no.
    pub fn yes(&mut self, labels: &[(&'static str, &str)], yes: bool) -> &mut Self {
        self.add(labels, yes.into())
    }

    /// Adds a time in seconds.
    pub fn time(&mut self, labels: &[(&'static str, &str)], time: Duration) -> &mut Self {
        self.line(labels, &seconds(time))
    }

    fn line(&mut self, labels: &[(&'static str, &str)], value: &str) -> &mut Self {
        let text = &mut self.text.0;
        text.push_str(self.name);
        for (index, (label, value)) in labels.iter().enumerate() {
            let value = value.replace('\\', "\\\\").replace('"', "\\\"");
            let value = value.replace('\n', "\\n");
            let before = if index == 0 { '{' } else { ',' };
            let _ = write!(text, "{before}{label}=\"{value}\"");
        }
        let after = if labels.is_empty() { "" } else { "}" };
        let _ = writeln!(text, "{after} {value}");
        self
    }
}

fn seconds(time: Duration) -> String {
    let (seconds, ms) = (time.as_secs(), time.subsec_millis());
    if ms == 0 {
        seconds.to_string()
    } else {
        format!("{seconds}.{ms:03}")
    }
}

/// In milliseconds. The canary has 900 ms (spec 013).
const BOUNDS: [u64; 9] = [20, 50, 100, 200, 500, 900, 2_000, 5_000, 10_000];

/// Counts how long something took.
#[derive(Clone, Debug, Default)]
pub struct Times {
    /// Those within each bound, and not within the one before.
    counts: [u64; BOUNDS.len()],
    count: u64,
    sum: Duration,
}

impl Times {
    /// It took this long once more.
    pub fn add(&mut self, time: Duration) {
        let within = |(bound, _): &(&u64, &mut u64)| time <= Duration::from_millis(**bound);
        if let Some((_, count)) = BOUNDS.iter().zip(&mut self.counts).find(within) {
            *count += 1;
        }
        self.count += 1;
        self.sum += time;
    }
}

/// How often to read the files again.
const READ_EVERY: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(86_400);
/// PROVISIONAL (spec 016, A7). No document says how long before.
const WARN_BEFORE: Duration = Duration::from_secs(14 * 86_400);

/// Watches when the certificates of a program expire (spec 016, A7).
#[derive(Debug, Default)]
pub struct Certificates {
    /// Each with the moment at which it expires. Zero if it cannot be read.
    files: BTreeMap<PathBuf, u64>,
    read_at: Option<Uptime>,
    warned_at: BTreeMap<PathBuf, Uptime>,
}

impl Certificates {
    /// Watches these files.
    pub fn new(files: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            files: files.into_iter().map(|file| (file, 0)).collect(),
            ..Self::default()
        }
    }

    /// Writes when they expire, and warns in the log. Call it about once a second.
    pub fn look(&mut self, now: Now, metrics: &mut Metrics) {
        let due = |at| now.uptime.since(at) >= READ_EVERY;
        if self.read_at.is_none_or(due) {
            self.read_at = Some(now.uptime);
            for (file, expires) in &mut self.files {
                let read: Result<_, TlsError> = expires_at(file);
                *expires = *read.as_ref().unwrap_or(&0);
                let left = expires.saturating_sub(now.wall.as_millis());
                let said = self.warned_at.get(file);
                let silent = said.is_none_or(|at| now.uptime.since(*at) >= DAY);
                if u128::from(left) > WARN_BEFORE.as_millis() {
                    // The next one is news again.
                    self.warned_at.remove(file);
                } else if silent {
                    self.warned_at.insert(file.clone(), now.uptime);
                    let file = file.display();
                    match read {
                        Ok(at) => {
                            warn!(%file, expires = utc(at), "a certificate expires soon, or has");
                        }
                        Err(error) => warn!(%error, "a certificate cannot be read"),
                    }
                }
            }
        }
        if self.files.is_empty() {
            return;
        }
        let mut numbers = metrics.gauge(
            "caudalis_certificate_expires_seconds",
            "When the certificate in this file expires, in seconds since 1970. 0 if it cannot be read.",
        );
        for (file, expires) in &self.files {
            let file = file.to_string_lossy();
            numbers.add(&[("file", &file)], expires / 1_000);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use caudalis_proto::Timestamp;

    use super::*;

    /// AC1.
    #[test]
    fn a_page_is_what_prometheus_reads() {
        let mut metrics = Metrics::default();
        let mut numbers = metrics.counter("caudalis_x_total", "How\nmany.");
        numbers.add(&[("a", "b\"\\\n"), ("c", "")], 5).add(&[], 6);
        let mut numbers = metrics.gauge("caudalis_y_seconds", "How long.");
        numbers.time(&[], Duration::from_millis(1_050));
        numbers.time(&[("a", "b")], Duration::from_secs(3));
        numbers.yes(&[("a", "c")], true);
        let mut times = Times::default();
        for ms in [5, 20, 21, 700, 60_000] {
            times.add(Duration::from_millis(ms));
        }
        metrics.times("caudalis_z_seconds", "Each.", &times);
        let expected = r#"# HELP caudalis_x_total How\nmany.
# TYPE caudalis_x_total counter
caudalis_x_total{a="b\"\\\n",c=""} 5
caudalis_x_total 6
# HELP caudalis_y_seconds How long.
# TYPE caudalis_y_seconds gauge
caudalis_y_seconds 1.050
caudalis_y_seconds{a="b"} 3
caudalis_y_seconds{a="c"} 1
# HELP caudalis_z_seconds Each.
# TYPE caudalis_z_seconds histogram
caudalis_z_seconds_bucket{le="0.020"} 2
caudalis_z_seconds_bucket{le="0.050"} 3
caudalis_z_seconds_bucket{le="0.100"} 3
caudalis_z_seconds_bucket{le="0.200"} 3
caudalis_z_seconds_bucket{le="0.500"} 3
caudalis_z_seconds_bucket{le="0.900"} 4
caudalis_z_seconds_bucket{le="2"} 4
caudalis_z_seconds_bucket{le="5"} 4
caudalis_z_seconds_bucket{le="10"} 4
caudalis_z_seconds_bucket{le="+Inf"} 5
caudalis_z_seconds_sum 60.746
caudalis_z_seconds_count 5
"#;
        assert_eq!(metrics.as_str(), expected);
    }

    /// AC5.
    #[test]
    fn a_certificate_that_expires_is_told_once_a_day() {
        let file = std::env::temp_dir().join(format!("caudalis-expiry-{:x}", crate::random()));
        std::fs::write(&file, crate::certificate::tests::EXAMPLE).unwrap();
        let expires = crate::certificate::tests::EXPIRES_MS;
        let mut certificates = Certificates::new([file.clone()]);
        let days = |days: u64| days * 86_400_000;
        let mut look = |uptime: u64, left: u64| {
            let mut metrics = Metrics::default();
            let now = Now {
                uptime: Uptime::from_millis(uptime),
                wall: Timestamp::from_millis(expires - left),
            };
            certificates.look(now, &mut metrics);
            let warned = certificates.warned_at.get(&file).map(|at| at.as_millis());
            (metrics.as_str().to_owned(), warned)
        };
        let (page, warned) = look(0, days(15));
        let line = format!("\"}} {}\n", expires / 1_000);
        assert!(page.ends_with(&line), "{page}");
        assert_eq!(warned, None);
        assert_eq!(look(days(1), days(14)).1, Some(days(1)));
        assert_eq!(look(days(2) - 1, days(13)).1, Some(days(1)));
        assert_eq!(look(days(3), days(12)).1, Some(days(3)));
        // Long ago.
        assert_eq!(look(days(5), 0).1, Some(days(5)));
        // A minute later the file is gone, and the page says so.
        std::fs::remove_file(&file).unwrap();
        assert!(look(days(5) + 59_999, 0).0.ends_with(&line));
        assert!(look(days(5) + 60_000, 0).0.ends_with("\"} 0\n"));
        assert_eq!(Metrics::default().as_str(), "");
    }
}
