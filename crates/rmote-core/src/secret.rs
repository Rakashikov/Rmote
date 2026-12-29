//! A password or a passphrase, for as short a time as possible.

use std::fmt;

use zeroize::Zeroizing;

/// Is wiped from memory when it is not needed any more, and never shows itself.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self(Zeroizing::new(text))
    }
}

impl Secret {
    pub(crate) fn text(&self) -> &str {
        &self.0
    }
}

impl Secret {
    /// For the user, who wants to see or export it. Nothing else has a reason to.
    pub fn reveal(&self) -> &str {
        self.text()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}
