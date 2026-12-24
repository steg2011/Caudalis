//! Spec 004, AC12: every message can still be exchanged with the previous release.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use caudalis_proto::{FROZEN_SCHEMA, Message, SCHEMA};
use prost_types::{DescriptorProto, EnumDescriptorProto, FileDescriptorSet};

/// Everything that decides how bytes are read: a line for each field and enum value.
type Schema = BTreeMap<String, String>;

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
}

/// What the old release relies on and the new one does not keep.
fn broken(old: &Schema, new: &Schema) -> Vec<String> {
    let kept = |(line, meaning): &(&String, &String)| new.get(*line) == Some(*meaning);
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
}
