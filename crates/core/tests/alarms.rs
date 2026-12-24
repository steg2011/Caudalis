//! Spec 016, AC3: an alarm of a kind that is not in the list would be missing in the metrics.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use caudalis_core::Alarm;

#[test]
fn inv_14_19_every_kind_of_alarm_is_counted() {
    let source = include_str!("../src/site.rs");
    let (_, kinds) = source.split_once("pub fn kind(&self)").unwrap();
    let (kinds, _) = kinds.split_once("\n    }\n").unwrap();
    let kinds: Vec<_> = kinds.split('"').skip(1).step_by(2).collect();
    assert_eq!(kinds, Alarm::KINDS);
    let once: BTreeSet<_> = kinds.iter().collect();
    assert_eq!(once.len(), kinds.len());
}
