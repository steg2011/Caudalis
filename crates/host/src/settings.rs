use std::collections::BTreeSet;
use std::fmt::Display;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

/// A mistake in a configuration file.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {problem}")]
pub struct BadSettings {
    /// Where. Zero if it is about the file as a whole.
    pub line: usize,
    /// What is wrong.
    pub problem: String,
}

/// One line: a key, and the words after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    number: usize,
    key: String,
    words: Vec<String>,
}

/// Reads a configuration file: lines of a key and words (spec 009, A2).
///
/// Words are separated by blanks. One that contains blanks, or is empty, stands in double
/// quotes; `\"` and `\\` stand for a quote and a backslash there. `#` where a word could begin
/// starts a comment.
pub fn read_settings(text: &str) -> Result<Vec<Line>, BadSettings> {
    let mut lines = Vec::new();
    for (number, line) in (1..).zip(text.lines()) {
        let words = words(line).map_err(|problem| BadSettings {
            line: number,
            problem: problem.to_owned(),
        })?;
        let mut words = words.into_iter();
        if let Some(key) = words.next() {
            lines.push(Line {
                number,
                key,
                words: words.collect(),
            });
        }
    }
    Ok(lines)
}

fn words(line: &str) -> Result<Vec<String>, &'static str> {
    let mut words = Vec::new();
    let mut rest = line.chars().peekable();
    loop {
        while rest.next_if(|c| c.is_whitespace()).is_some() {}
        let mut word = String::new();
        match rest.next() {
            None | Some('#') => return Ok(words),
            Some('"') => loop {
                match rest.next() {
                    None => return Err("a quote is not closed"),
                    Some('"') => break,
                    Some('\\') => match rest.next() {
                        Some(c @ ('"' | '\\')) => word.push(c),
                        _ => return Err("a backslash must be followed by a quote or another"),
                    },
                    Some(c) => word.push(c),
                }
            },
            Some(first) => {
                word.push(first);
                while let Some(c) = rest.next_if(|c| !c.is_whitespace() && *c != '"') {
                    word.push(c);
                }
            }
        }
        if rest.peek().is_some_and(|c| !c.is_whitespace()) {
            return Err("a blank is missing next to a quote");
        }
        words.push(word);
    }
}

impl Line {
    /// The first word.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Something is wrong with this line.
    pub fn wrong(&self, problem: impl Display) -> BadSettings {
        BadSettings {
            line: self.number,
            problem: format!("{}: {problem}", self.key),
        }
    }

    /// Exactly this many words after the key.
    pub fn exactly<const N: usize>(&self) -> Result<[&str; N], BadSettings> {
        let words: Vec<_> = self.words.iter().map(String::as_str).collect();
        let found = words.len();
        words
            .try_into()
            .map_err(|_| self.wrong(format!("{N} words expected, {found} found")))
    }

    /// This many words, and any that follow.
    pub fn first<const N: usize>(&self) -> Result<([&str; N], &[String]), BadSettings> {
        let few = || self.wrong(format!("at least {N} words expected"));
        let (first, rest) = self.words.split_at_checked(N).ok_or_else(few)?;
        let first: Vec<_> = first.iter().map(String::as_str).collect();
        Ok((first.try_into().map_err(|_| few())?, rest))
    }

    /// The only word, as something else.
    pub fn only<T: FromStr<Err: Display>>(&self) -> Result<T, BadSettings> {
        let [word] = self.exactly()?;
        self.parse(word)
    }

    /// A word of this line as something else.
    pub fn parse<T: FromStr<Err: Display>>(&self, word: &str) -> Result<T, BadSettings> {
        word.parse()
            .map_err(|error| self.wrong(format!("{word:?}: {error}")))
    }

    /// The only word as a time, such as `500ms`, `3s` or `2min`.
    pub fn time(&self) -> Result<Duration, BadSettings> {
        let [word] = self.exactly()?;
        let digits = word.trim_end_matches(|c: char| !c.is_ascii_digit());
        let number: u32 = self.parse(digits)?;
        let unit = match &word[digits.len()..] {
            "ms" => Duration::from_millis(1),
            "s" => Duration::from_secs(1),
            "min" => Duration::from_secs(60),
            _ => return Err(self.wrong("a time looks like 500ms, 3s or 2min")),
        };
        Ok(unit * number)
    }

    /// The only word as a time within limits. Outside them the program would not do what it is
    /// for.
    pub fn time_within(&self, least: Duration, most: Duration) -> Result<Duration, BadSettings> {
        let time = self.time()?;
        if (least..=most).contains(&time) {
            Ok(time)
        } else {
            Err(self.wrong(format!("must be from {least:?} to {most:?}")))
        }
    }

    /// The only word as a file.
    pub fn path(&self) -> Result<PathBuf, BadSettings> {
        let [word] = self.exactly()?;
        if word.is_empty() {
            return Err(self.wrong("a file needs a name"));
        }
        Ok(word.into())
    }

    /// The only word as an address to listen on.
    pub fn address(&self) -> Result<SocketAddr, BadSettings> {
        self.only()
    }
}

/// Notes which keys have been seen, for those that may come only once.
#[derive(Debug, Default)]
pub struct Once(BTreeSet<String>);

impl Once {
    /// Fails if this key has been seen before.
    pub fn check(&mut self, line: &Line) -> Result<(), BadSettings> {
        if self.0.insert(line.key.clone()) {
            Ok(())
        } else {
            Err(line.wrong("may be given only once"))
        }
    }

    /// Whether this key has been seen.
    pub fn has(&self, key: &str) -> bool {
        self.0.contains(key)
    }

    /// Fails if one of these has not been seen.
    pub fn need(&self, keys: &[&str]) -> Result<(), BadSettings> {
        let missing = keys.iter().find(|key| !self.0.contains(**key));
        missing.map_or(Ok(()), |key| {
            Err(BadSettings {
                line: 0,
                problem: format!("{key} is missing"),
            })
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn all(text: &str) -> Vec<Vec<String>> {
        let lines = read_settings(text).unwrap().into_iter();
        lines
            .map(|line| [vec![line.key], line.words].concat())
            .collect()
    }

    #[test]
    fn lines_are_split_into_words() {
        let text = "# a comment\n\n  node a1  # which one\ntext \"MIND THE #1 GAP\" \"\" a#b\r\n";
        assert_eq!(
            all(text),
            [
                vec!["node", "a1"],
                vec!["text", "MIND THE #1 GAP", "", "a#b"]
            ]
        );
        assert_eq!(
            all(r#"x "say \"no\" \\ yes""#),
            [[r"x", r#"say "no" \ yes"#]]
        );
    }

    #[test]
    fn mistakes_are_reported_with_their_line() {
        for (text, line, problem) in [
            ("a\nb \"c", 2, "not closed"),
            ("a \"c\"d", 1, "blank is missing"),
            ("a c\"d\"", 1, "blank is missing"),
            ("a \"\\n\"", 1, "backslash"),
        ] {
            let error = read_settings(text).unwrap_err();
            assert_eq!(error.line, line);
            assert!(error.problem.contains(problem), "{error}");
        }
        let lines = read_settings("size 12 30\nwait 5").unwrap();
        let error = lines[0].exactly::<1>().unwrap_err();
        assert_eq!(error.to_string(), "line 1: size: 1 words expected, 2 found");
        assert!(lines[0].first::<3>().is_err());
        assert_eq!(lines[0].first::<1>().unwrap().1, ["30"]);
        assert!(lines[1].time().is_err());
        assert!(lines[1].address().is_err());
        let mut once = Once::default();
        once.check(&lines[0]).unwrap();
        assert!(once.check(&lines[0]).is_err());
        assert!(once.need(&["size"]).is_ok() && once.need(&["size", "node"]).is_err());
    }

    #[test]
    fn times_have_a_unit() {
        let time = |word: &str| read_settings(&format!("t {word}")).unwrap()[0].time();
        assert_eq!(time("250ms"), Ok(Duration::from_millis(250)));
        assert_eq!(time("3s"), Ok(Duration::from_secs(3)));
        assert_eq!(time("2min"), Ok(Duration::from_secs(120)));
        for wrong in ["3", "s", "3 s", "-3s", "3h", "99999999999s", "3é", "é"] {
            assert!(time(wrong).is_err(), "{wrong}");
        }
    }

    proptest! {
        /// AC1: whatever is in the file, it is read or refused.
        #[test]
        fn no_file_makes_it_panic(text in "\\PC*(\n|\\PC|[\"\\\\# ])*") {
            for line in read_settings(&text).unwrap_or_default() {
                let _ = (line.time(), line.address(), line.path());
                let _ = (line.exactly::<2>(), line.first::<1>());
            }
        }

        /// What is quoted comes out as it went in.
        #[test]
        fn a_quoted_word_is_kept(word in "\\PC*") {
            let quoted = word.replace('\\', "\\\\").replace('"', "\\\"");
            let lines = read_settings(&format!("key \"{quoted}\" end")).unwrap();
            prop_assert_eq!(lines[0].exactly::<2>().unwrap(), [word.as_str(), "end"]);
        }
    }
}
