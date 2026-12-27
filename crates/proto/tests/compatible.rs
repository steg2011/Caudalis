//! Spec 004, AC12: every message can still be exchanged with the previous release.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use caudalis_proto::{FROZEN_SCHEMA, Message, SCHEMA};
use prost_types::{DescriptorProto, EnumDescriptorProto, FileDescriptorSet};

/// Everything that decides how bytes are read: a line for each field and enum value, and one for each
/// range of numbers that a message or an enum has set aside, never to be used again.
type Schema = BTreeMap<String, String>;

/// What a line says of numbers that are set aside. No field and no enum value has such a meaning.
const RESERVED: &str = "reserved";

fn schema(descriptors: &[u8]) -> Schema {
    let set = FileDescriptorSet::decode(descriptors).unwrap();
    describe(&set)
}

fn describe(set: &FileDescriptorSet) -> Schema {
    let mut lines = Schema::new();
    for file in &set.file {
        for message in &file.message_type {
            describe_message(&mut lines, file.package(), message);
        }
        for list in &file.enum_type {
            describe_enum(&mut lines, file.package(), list);
        }
    }
    lines
}

fn describe_message(lines: &mut Schema, parent: &str, message: &DescriptorProto) {
    let name = format!("{parent}.{}", message.name());
    lines.insert(name.clone(), String::new());
    for field in &message.field {
        let real_oneof = field.oneof_index.filter(|_| !field.proto3_optional());
        let oneof = real_oneof.map(|n| message.oneof_decl[n as usize].name());
        let presence = field.proto3_optional().then_some("optional");
        lines.insert(
            format!("{name} = {}", field.number()),
            format!(
                "{} {:?} {:?} {} {oneof:?} {presence:?}",
                field.name(),
                field.label(),
                field.r#type(),
                field.type_name(),
            ),
        );
    }
    for range in &message.reserved_range {
        // The end of a range of a message is the first number after it.
        let line = format!("{name} = {}..{}", range.start(), range.end() - 1);
        lines.insert(line, RESERVED.to_owned());
    }
    for nested in &message.nested_type {
        describe_message(lines, &name, nested);
    }
    for list in &message.enum_type {
        describe_enum(lines, &name, list);
    }
}

fn describe_enum(lines: &mut Schema, parent: &str, list: &EnumDescriptorProto) {
    let name = format!("{parent}.{}", list.name());
    for value in &list.value {
        let line = format!("{name} = {}", value.number());
        lines.insert(line, value.name().to_owned());
    }
    for range in &list.reserved_range {
        let line = format!("{name} = {}..{}", range.start(), range.end());
        lines.insert(line, RESERVED.to_owned());
    }
}

/// The message or enum of a line, and its number or its range of numbers.
fn numbers(line: &str) -> Option<(&str, i64, i64)> {
    let (name, numbers) = line.split_once(" = ")?;
    let (first, last) = numbers.split_once("..").unwrap_or((numbers, numbers));
    Some((name, first.parse().ok()?, last.parse().ok()?))
}

/// What the old release relies on and the new one does not keep. A number that the old release has set
/// aside is kept as long as the new one gives it to nothing.
fn broken(old: &Schema, new: &Schema) -> Vec<String> {
    let used = |line: &String| {
        let Some((name, first, last)) = numbers(line) else {
            return false;
        };
        let taken = new.iter().filter(|(_, meaning)| *meaning != RESERVED);
        let mut taken = taken.filter_map(|(line, _)| numbers(line));
        taken.any(|(other, number, _)| other == name && (first..=last).contains(&number))
    };
    let kept = |(line, meaning): &(&String, &String)| match meaning.as_str() {
        RESERVED => !used(line),
        _ => new.get(*line) == Some(*meaning),
    };
    let lost = old.iter().filter(|entry| !kept(entry));
    lost.map(|(line, _)| line.clone()).collect()
}

#[test]
fn inv_29_the_schema_keeps_everything_the_previous_release_uses() {
    let frozen = schema(FROZEN_SCHEMA);
    assert!(frozen.len() > 100);
    assert_eq!(broken(&frozen, &schema(SCHEMA)), Vec::<String>::new());
}

#[test]
fn inv_29_the_comparison_notices_every_kind_of_break() {
    let set = FileDescriptorSet::decode(SCHEMA).unwrap();
    let old = describe(&set);
    let command = |set: &mut FileDescriptorSet, change: fn(&mut DescriptorProto)| {
        let files = set.file.iter_mut();
        let mut messages = files.flat_map(|f| &mut f.message_type);
        change(messages.find(|m| m.name() == "Command").unwrap());
    };
    let changes: [fn(&mut DescriptorProto); 5] = [
        |m| drop(m.field.remove(0)),
        |m| m.field[0].number = Some(77),
        |m| m.field[0].r#type = Some(4),
        |m| m.field[0].name = Some("something_else".into()),
        |m| m.field.swap(0, 1),
    ];
    let results = changes.map(|change| {
        let mut new = set.clone();
        command(&mut new, change);
        broken(&old, &describe(&new)).len()
    });
    // The order in the file does not matter.
    assert_eq!(results, [1, 1, 1, 1, 0]);
    let mut new = set.clone();
    new.file[0].enum_type[0].value.remove(1);
    assert_eq!(broken(&old, &describe(&new)).len(), 1);
    // A number that was set aside is given to nothing, whether the new release still sets it aside or not.
    let aside = |set: &mut FileDescriptorSet, first: i32, after: i32| {
        command(set, |m| m.reserved_range.clear());
        let files = set.file.iter_mut();
        let mut messages = files.flat_map(|f| &mut f.message_type);
        let message = messages.find(|m| m.name() == "Command").unwrap();
        let range = prost_types::descriptor_proto::ReservedRange {
            start: Some(first),
            end: Some(after),
        };
        message.reserved_range.push(range);
    };
    let number = set.file.iter().flat_map(|f| &f.message_type);
    let number = number.filter(|m| m.name() == "Command");
    let number = number.map(|m| m.field[0].number()).next().unwrap();
    let mut before = set.clone();
    aside(&mut before, number, number + 1);
    assert_eq!(broken(&describe(&before), &old).len(), 1);
    aside(&mut before, number - 1, number + 3);
    assert_eq!(broken(&describe(&before), &old).len(), 1);
    aside(&mut before, 10_000, 10_005);
    assert_eq!(broken(&describe(&before), &old), Vec::<String>::new());
    assert_eq!(
        broken(&describe(&before), &describe(&before)),
        Vec::<String>::new()
    );
}
