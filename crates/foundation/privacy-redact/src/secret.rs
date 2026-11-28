use std::fmt;
use zeroize::{Zeroize, Zeroizing};

/// An owned secret with explicit access and zeroizing destruction.
pub struct Redacted<T: Zeroize>(Zeroizing<T>);

pub type SecretString = Redacted<String>;

impl<T: Zeroize> Redacted<T> {
    pub fn new(value: T) -> Self {
        Self(Zeroizing::new(value))
    }

    pub fn expose_secret(&self) -> &T {
        &self.0
    }
}

impl<T: Zeroize> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl<T: Zeroize> fmt::Display for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn explicit_access_masked_formatting_and_zeroizing_drop() {
        let secret = SecretString::new("fixture-value".into());
        assert_eq!(secret.expose_secret(), "fixture-value");
        assert_eq!(format!("{secret} {secret:?}"), "*** ***");
        struct Probe<'a>(&'a Cell<bool>);
        impl Zeroize for Probe<'_> {
            fn zeroize(&mut self) {
                self.0.set(true);
            }
        }
        let cleared = Cell::new(false);
        drop(Redacted::new(Probe(&cleared)));
        assert!(cleared.get());
    }
}
