use std::io::ErrorKind;
use std::path::PathBuf;

use caudalis_host::write_atomically;
use caudalis_proto::{Bytes, checksum};

use crate::{StateStore, StoreError};

/// The agent's state in a file that is replaced as a whole. It begins with a checksum: a
/// damaged state could show a wrong limit, or forget an epoch.
#[derive(Clone, Debug)]
pub struct StateFile(pub PathBuf);

impl StateStore for StateFile {
    fn load(&self) -> Result<Option<Bytes>, StoreError> {
        match std::fs::read(&self.0) {
            Ok(bytes) => {
                let mut bytes = Bytes::from(bytes);
                let damaged = || StoreError(format!("{} is damaged", self.0.display()));
                if bytes.len() < 8 {
                    return Err(damaged());
                }
                let sum = bytes.split_to(8);
                if checksum(&bytes).to_le_bytes() != *sum {
                    return Err(damaged());
                }
                Ok(Some(bytes))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(StoreError(error.to_string())),
        }
    }

    fn save(&mut self, state: Bytes) -> Result<(), StoreError> {
        let bytes = [&checksum(&state).to_le_bytes(), &*state].concat();
        write_atomically(&self.0, &bytes).map_err(|error| StoreError(error.to_string()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_state_is_not_used() {
        let name = format!("caudalis-state-{}", caudalis_host::random());
        let path = std::env::temp_dir().join(name);
        let mut file = StateFile(path.clone());
        assert_eq!(file.load(), Ok(None));
        file.save(b"state".as_slice().into()).unwrap();
        assert_eq!(file.load(), Ok(Some(b"state".as_slice().into())));
        let whole = std::fs::read(&path).unwrap();
        for index in 0..whole.len() {
            let mut bytes = whole.clone();
            bytes[index] ^= 1;
            std::fs::write(&path, &bytes).unwrap();
            assert!(file.load().is_err(), "byte {index}");
        }
        for length in 0..whole.len() {
            std::fs::write(&path, &whole[..length]).unwrap();
            assert!(file.load().is_err(), "{length} bytes");
        }
        std::fs::remove_file(&path).unwrap();
    }
}
