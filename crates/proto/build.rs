//! Generates Rust types from the protobuf files, and descriptors of the present and the
//! frozen schema.

use std::path::PathBuf;

use prost::Message;

const FIELD: &str = "caudalis/field/v1/field.proto";
const CONTROL: &str = "caudalis/control/v1/control.proto";
const LOG: &str = "caudalis/log/v1/log.proto";
const LEASE: &str = "caudalis/lease/v1/lease.proto";
const API: &str = "caudalis/api/v1/api.proto";
const CABINET: &str = "caudalis/cabinet/v1/cabinet.proto";
const MANAGE: &str = "caudalis/manage/v1/manage.proto";
const SHARE: &str = "caudalis/share/v1/share.proto";
const ALARM: &str = "caudalis/alarm/v1/alarm.proto";
const SIGN: &str = "caudalis/sign/v1/sign.proto";
const DEMO: &str = "caudalis/demo/v1/demo.proto";
const PLUGIN: &str = "caudalis/plugin/v1/plugin.proto";

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=proto");
    println!("cargo:rerun-if-changed=frozen");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    prost_build::Config::new()
        .bytes(["."])
        .compile_protos(&[FIELD], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .extern_path(".caudalis.field.v1", "crate::field")
        .compile_protos(&[CONTROL], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .extern_path(".caudalis.field.v1", "crate::field")
        .extern_path(".caudalis.control.v1", "crate::control")
        .compile_protos(&[LOG], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .compile_protos(&[MANAGE], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .compile_protos(&[ALARM], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .compile_protos(&[SIGN], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .extern_path(".caudalis.field.v1", "crate::field")
        .compile_protos(&[SHARE], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .extern_path(".caudalis.field.v1", "crate::field")
        .enable_type_names()
        .compile_protos(&[PLUGIN], &["proto"])?;
    prost_build::Config::new()
        .bytes(["."])
        .extern_path(".caudalis.field.v1", "crate::field")
        .extern_path(".caudalis.control.v1", "crate::control")
        .extern_path(".caudalis.log.v1", "crate::log")
        .extern_path(".caudalis.manage.v1", "crate::manage")
        .extern_path(".caudalis.share.v1", "crate::share")
        .extern_path(".caudalis.alarm.v1", "crate::alarm")
        .extern_path(".caudalis.plugin.v1", "crate::plugin")
        .extern_path(".caudalis.sign.v1", "crate::sign")
        .enable_type_names()
        .file_descriptor_set_path(out.join("current.bin"))
        .compile_protos(&[API, LEASE, CABINET, DEMO], &["proto"])?;
    let frozen = prost_build::Config::new().load_fds(&[FIELD, LOG], &["frozen"])?;
    std::fs::write(out.join("frozen.bin"), frozen.encode_to_vec())
}
