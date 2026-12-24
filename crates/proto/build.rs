//! Generates Rust types from the protobuf files, and descriptors of the present and the
//! frozen schema.

use std::path::PathBuf;

use prost::Message;

const FILES: [&str; 3] = [
    "caudalis/field/v1/field.proto",
    "caudalis/log/v1/log.proto",
    "caudalis/lease/v1/lease.proto",
];

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=proto");
    println!("cargo:rerun-if-changed=frozen");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    prost_build::Config::new()
        .bytes(["."])
        .compile_protos(&FILES[..1], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .extern_path(".caudalis.field.v1", "crate::field")
        .file_descriptor_set_path(out.join("current.bin"))
        .compile_protos(&FILES[1..], &["proto"])?;
    let frozen = prost_build::Config::new().load_fds(&FILES[..2], &["frozen"])?;
    std::fs::write(out.join("frozen.bin"), frozen.encode_to_vec())
}
