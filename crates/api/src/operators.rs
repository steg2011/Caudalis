use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use ring::digest::{SHA256, digest};

/// What somebody may do. Each role may do all that those before it may.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// See everything.
    Viewer,
    /// Send the commands that change nothing, by which a probe measures (spec 013).
    Probe,
    /// Act on the road.
    Operator,
    /// Hand control over to another site.
    Supervisor,
    /// Change the road itself, such as which speed signs act together (spec 036).
    Administrator,
}

impl FromStr for Role {
    type Err = OperatorsError;

    fn from_str(role: &str) -> Result<Self, OperatorsError> {
        match role {
            "viewer" => Ok(Self::Viewer),
            "probe" => Ok(Self::Probe),
            "operator" => Ok(Self::Operator),
            "supervisor" => Ok(Self::Supervisor),
            "administrator" => Ok(Self::Administrator),
            _ => Err(OperatorsError::Role(role.to_owned())),
        }
    }
}

/// Somebody who may use the API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operator {
    /// Goes into the event log.
    pub name: String,
    /// What they may do.
    pub role: Role,
}

/// The list of operators cannot be used.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OperatorsError {
    /// There is no such role.
    #[error("no role {0:?}: use viewer, probe, operator, supervisor or administrator")]
    Role(String),
    /// A line is not `name role hash`.
    #[error("line {0} is not a name, a role and the SHA-256 of a token in hexadecimal")]
    Line(usize),
    /// Two have the same name or token.
    #[error("line {0} repeats a name or a token")]
    Twice(usize),
}

/// Everybody who may use the API.
///
/// PROVISIONAL: operator identity is an open question (spec 008, A5).
#[derive(Clone, Debug, Default)]
pub struct Operators(BTreeMap<[u8; 32], Operator>);

/// The SHA-256 of a token.
pub fn token_hash(token: &str) -> [u8; 32] {
    let mut hash = [0; 32];
    hash.copy_from_slice(digest(&SHA256, token.as_bytes()).as_ref());
    hash
}

fn from_hex(hex: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
    if pairs.len() != bytes.len() || !rest.is_empty() {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(pairs) {
        for digit in pair {
            let value = char::from(*digit).to_digit(16)?;
            *byte = (*byte << 4) | u8::try_from(value).ok()?;
        }
    }
    Some(bytes)
}

impl Operators {
    /// Adds somebody. Returns false if the name or the token is taken.
    pub fn add(&mut self, operator: Operator, token_hash: [u8; 32]) -> bool {
        let taken = self.0.values().any(|known| known.name == operator.name);
        if taken || self.0.contains_key(&token_hash) {
            return false;
        }
        self.0.insert(token_hash, operator);
        true
    }

    /// Whose token is it? Looking it up by its hash tells nothing about the tokens that
    /// exist, however long it takes.
    pub fn find(&self, token: &str) -> Option<&Operator> {
        self.0.get(&token_hash(token))
    }

    /// The names of all.
    pub fn names(&self) -> BTreeSet<&str> {
        self.0.values().map(|known| known.name.as_str()).collect()
    }
}

/// One line for each operator: name, role, SHA-256 of the token in hexadecimal. Empty lines and
/// lines that start with `#` do not count.
impl FromStr for Operators {
    type Err = OperatorsError;

    fn from_str(text: &str) -> Result<Self, OperatorsError> {
        let mut operators = Self::default();
        for (number, line) in (1..).zip(text.lines()) {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let words: Vec<_> = line.split_whitespace().collect();
            let [name, role, hash] = words.as_slice() else {
                return Err(OperatorsError::Line(number));
            };
            let hash = from_hex(hash).ok_or(OperatorsError::Line(number))?;
            let operator = Operator {
                name: (*name).to_owned(),
                role: role.parse()?,
            };
            if !operators.add(operator, hash) {
                return Err(OperatorsError::Twice(number));
            }
        }
        Ok(operators)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The SHA-256 of `secret`, from another program.
    const HASH: &str = "2bb80d537b1da3e38bd30361aa855686bde0eacd7162fef6a25fe97bf527a25b";

    #[test]
    fn a_list_of_operators_is_read() {
        let list = format!(
            "# shift A\n\nkim operator {HASH}\nlee viewer {}\n",
            "0".repeat(64)
        );
        let operators: Operators = list.parse().unwrap();
        let kim = operators.find("secret").unwrap();
        assert_eq!((kim.name.as_str(), kim.role), ("kim", Role::Operator));
        assert_eq!(operators.find("Secret"), None);
        assert_eq!(operators.names(), ["kim", "lee"].into());
    }

    #[test]
    fn a_list_with_a_mistake_is_refused() {
        let twice = format!("kim operator {HASH}\nlee viewer {HASH}");
        for (list, error) in [
            (format!("kim {HASH}"), OperatorsError::Line(1)),
            ("\nkim operator 00".into(), OperatorsError::Line(2)),
            (
                format!("kim operator {}", "é".repeat(32)),
                OperatorsError::Line(1),
            ),
            (
                format!("kim king {HASH}"),
                OperatorsError::Role("king".into()),
            ),
            (twice, OperatorsError::Twice(2)),
        ] {
            assert_eq!(list.parse::<Operators>().err(), Some(error), "{list}");
        }
    }
}
