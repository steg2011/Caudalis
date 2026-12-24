use std::io::ErrorKind;
use std::path::PathBuf;

use caudalis_host::write_atomically;
use caudalis_proto::Bytes;

use crate::{StateStore, StoreError};

/// The agent's state in a file that is replaced as a whole.
#[derive(Clone, Debug)]
pub struct StateFile(pub PathBuf);

impl StateStore for StateFile {
    fn load(&self) -> Result<Option<Bytes>, StoreError> {
        match std::fs::read(&self.0) {
            Ok(bytes) => Ok(Some(bytes.into())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(StoreError(error.to_string())),
        }
    }

    fn save(&mut self, state: Bytes) -> Result<(), StoreError> {
        write_atomically(&self.0, &state).map_err(|error| StoreError(error.to_string()))
    }
}
