use std::sync::LazyLock;

use caudalis_proto::SCHEMA;
use prost::{Message, Name};
use prost_reflect::{
    DescriptorPool, DeserializeOptions, DynamicMessage, MessageDescriptor, SerializeOptions,
};

/// This is not the JSON of the message expected.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct BadJson(String);

static POOL: LazyLock<DescriptorPool> =
    LazyLock::new(|| DescriptorPool::decode(SCHEMA).unwrap_or_default());

fn descriptor<M: Name>() -> Result<MessageDescriptor, BadJson> {
    let name = M::full_name();
    let found = POOL.get_message_by_name(&name);
    found.ok_or_else(|| BadJson(format!("no message {name}")))
}

/// The JSON that protobuf defines for a message, with fields that have their default value.
pub fn to_json<M: Message + Name>(message: &M) -> Result<String, BadJson> {
    let mut dynamic = DynamicMessage::new(descriptor::<M>()?);
    let bad = |error: String| BadJson(error);
    dynamic
        .merge(message.encode_to_vec().as_slice())
        .map_err(|error| bad(error.to_string()))?;
    let mut json = Vec::new();
    let options = SerializeOptions::new().skip_default_fields(false);
    let mut serializer = serde_json::Serializer::new(&mut json);
    dynamic
        .serialize_with_options(&mut serializer, &options)
        .map_err(|error| bad(error.to_string()))?;
    String::from_utf8(json).map_err(|error| bad(error.to_string()))
}

/// Reads a message. Unknown fields are an error: a typo in a command must not go unnoticed
/// (spec 008, A1).
pub fn from_json<M: Message + Name + Default>(json: &[u8]) -> Result<M, BadJson> {
    read(json, true)
}

/// Reads the answer of a server, which may be of a later release.
pub(crate) fn from_newer_json<M: Message + Name + Default>(json: &[u8]) -> Result<M, BadJson> {
    read(json, false)
}

fn read<M: Message + Name + Default>(json: &[u8], strict: bool) -> Result<M, BadJson> {
    let options = DeserializeOptions::new().deny_unknown_fields(strict);
    let mut deserializer = serde_json::Deserializer::from_slice(json);
    let descriptor = descriptor::<M>()?;
    let read = DynamicMessage::deserialize_with_options(descriptor, &mut deserializer, &options)
        .map_err(|error| BadJson(error.to_string()))?;
    deserializer
        .end()
        .map_err(|error| BadJson(error.to_string()))?;
    M::decode(read.encode_to_vec().as_slice()).map_err(|error| BadJson(error.to_string()))
}
