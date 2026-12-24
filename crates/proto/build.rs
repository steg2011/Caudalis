//! Generates Rust types from the protobuf files.

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=proto");
    prost_build::compile_protos(&["proto/caudalis/field/v1/field.proto"], &["proto"])
}
