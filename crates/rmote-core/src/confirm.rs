//! Asks Windows whether it is really the user who sits here: a face, a finger, or a PIN.

use windows::{
    Security::Credentials::UI::{
        UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
    },
    core::Result,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Confirmed {
    Yes,
    No,
    /// Nothing is set up for it on this computer.
    #[default]
    Impossible,
}

/// Waits for the user.
pub(crate) fn by_windows(message: &str) -> Confirmed {
    let ask = || -> Result<Confirmed> {
        let way = UserConsentVerifier::CheckAvailabilityAsync()?.join()?;
        if way != UserConsentVerifierAvailability::Available {
            return Ok(Confirmed::Impossible);
        }
        let said = UserConsentVerifier::RequestVerificationAsync(&message.into())?.join()?;
        Ok(if said == UserConsentVerificationResult::Verified {
            Confirmed::Yes
        } else {
            Confirmed::No
        })
    };
    ask().unwrap_or(Confirmed::Impossible)
}
