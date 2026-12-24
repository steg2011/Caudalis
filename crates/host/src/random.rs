use std::hash::{BuildHasher, RandomState};

/// A random number, different in every process. Good enough to name a tenure or to spread
/// retries. Not a secret.
pub fn random() -> u64 {
    // The standard library seeds each state from the operating system.
    RandomState::new().hash_one(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_differs() {
        assert_ne!(super::random(), super::random());
    }
}
