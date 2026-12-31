//! Encryption, and whether the server is the one it says to be. Windows decides first, then what the
//! user has allowed.

use std::{
    fmt::Write as _,
    io,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::{
        Resumption, WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{CryptoProvider, ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use sha2::{Digest as _, Sha256};

use crate::{SeenCertificate, shown};

/// Sessions that can be gone on with. The data of one line need a few.
const SESSIONS: usize = 32;

#[expect(
    deprecated,
    reason = "the other one needs a compiler of C, and SSH uses this one as well"
)]
fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| Arc::new(ring::default_provider()))
        .clone()
}

/// Whom Windows trusts. Takes a moment the first time, so not for the thread of the network.
pub(crate) fn roots() -> Option<Arc<WebPkiServerVerifier>> {
    static ROOTS: OnceLock<Option<Arc<WebPkiServerVerifier>>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            let mut roots = RootCertStore::empty();
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            WebPkiServerVerifier::builder_with_provider(roots.into(), provider())
                .build()
                .ok()
        })
        .clone()
}

/// Looks at the certificate of one server.
#[derive(Debug)]
pub(crate) struct Judge {
    roots: Option<Arc<WebPkiServerVerifier>>,
    allowed: Option<String>,
    /// The one that nobody trusts.
    shown: Mutex<Option<SeenCertificate>>,
}

impl Judge {
    pub(crate) fn new(roots: Option<Arc<WebPkiServerVerifier>>, allowed: Option<String>) -> Self {
        Self {
            roots,
            allowed,
            shown: Mutex::default(),
        }
    }

    pub(crate) fn shown(&self) -> Option<SeenCertificate> {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.take()
    }
}

impl ServerCertVerifier for Judge {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let error = match &self.roots {
            Some(roots) => {
                let judged = roots.verify_server_cert(
                    end_entity,
                    intermediates,
                    server_name,
                    ocsp_response,
                    now,
                );
                match judged {
                    Ok(fine) => return Ok(fine),
                    Err(error) => error,
                }
            }
            None => CertificateError::UnknownIssuer.into(),
        };
        let seen = seen(end_entity, &error);
        if self.allowed.as_ref() == Some(&seen.fingerprint) {
            return Ok(ServerCertVerified::assertion());
        }
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(seen);
        Err(error)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = &provider().signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, known)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = &provider().signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, known)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// For all lines to one server.
pub(crate) fn config(judge: Arc<Judge>) -> io::Result<ClientConfig> {
    Ok(ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(judge)
        .with_no_client_auth())
}

/// For one line and its data. Servers want to see that both belong together, and those of another
/// line do not.
pub(crate) fn of_its_own(config: &ClientConfig) -> Arc<ClientConfig> {
    let mut config = config.clone();
    config.resumption = Resumption::in_memory_sessions(SESSIONS);
    Arc::new(config)
}

fn seen(certificate: &[u8], error: &rustls::Error) -> SeenCertificate {
    let mut fingerprint = String::new();
    for byte in Sha256::digest(certificate) {
        let sign = if fingerprint.is_empty() { "" } else { ":" };
        let _ = write!(fingerprint, "{sign}{byte:02X}");
    }
    let Named { to, by, until } = read(certificate).unwrap_or_default();
    let why = match error {
        rustls::Error::InvalidCertificate(error) => match error {
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
                "It is not valid any more"
            }
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                "It is not valid yet"
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                "It belongs to a server with another name"
            }
            CertificateError::Revoked => "It was revoked",
            _ => "Windows does not know who made it",
        },
        _ => "Windows does not trust it",
    };
    SeenCertificate {
        is_own: to == by && !to.is_empty(),
        to,
        by,
        until,
        fingerprint,
        why: why.to_owned(),
    }
}

/// What a certificate says about itself.
#[derive(Default)]
struct Named {
    to: String,
    by: String,
    until: Option<i64>,
}

const SEQUENCE: u8 = 0x30;

/// The next thing in DER: what it is, what is in it, and the rest.
fn next(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&[tag, length], rest) = der.split_first_chunk()?;
    let (length, rest) = if length < 0x80 {
        (usize::from(length), rest)
    } else {
        let count = usize::from(length & 0x7f);
        if count == 0 || count > 4 {
            return None;
        }
        let (long, rest) = rest.split_at_checked(count)?;
        let length = long
            .iter()
            .fold(0, |sum, byte| (sum << 8) | usize::from(*byte));
        (length, rest)
    };
    let (inside, rest) = rest.split_at_checked(length)?;
    Some((tag, inside, rest))
}

fn read(der: &[u8]) -> Option<Named> {
    let (_, certificate, _) = next(der)?;
    let (_, mut rest, _) = next(certificate)?;
    // The version is not always there. Then the number of it, and how it is signed.
    if rest.first() == Some(&0xa0) {
        rest = next(rest)?.2;
    }
    let rest = next(next(rest)?.2)?.2;
    let (_, by, rest) = next(rest)?;
    let (_, valid, rest) = next(rest)?;
    let (_, to, _) = next(rest)?;
    let (tag, until, _) = next(next(valid)?.2)?;
    Some(Named {
        to: called(to),
        by: called(by),
        until: time(tag, until),
    })
}

/// The common name, or else that of the organisation.
fn called(mut names: &[u8]) -> String {
    let (mut common, mut organisation) = (None, None);
    while let Some((_, set, rest)) = next(names) {
        names = rest;
        let Some((SEQUENCE, pair, _)) = next(set) else {
            continue;
        };
        let Some((_, what, value)) = next(pair) else {
            continue;
        };
        let Some((tag, text, _)) = next(value) else {
            continue;
        };
        // Two bytes a letter.
        let text = if tag == 0x1e {
            let units = text.as_chunks::<2>().0.iter();
            let units: Vec<_> = units.map(|two| u16::from_be_bytes(*two)).collect();
            String::from_utf16_lossy(&units).into_bytes()
        } else {
            text.to_vec()
        };
        match what {
            [0x55, 4, 3] => common = common.or(Some(shown(&text))),
            [0x55, 4, 10] => organisation = organisation.or(Some(shown(&text))),
            _ => {}
        }
    }
    common.or(organisation).unwrap_or_default()
}

fn time(tag: u8, text: &[u8]) -> Option<i64> {
    let text = text.strip_suffix(b"Z")?;
    let text = match tag {
        0x17 => {
            let century: &[u8] = if *text.first()? < b'5' { b"20" } else { b"19" };
            [century, text].concat()
        }
        0x18 => text.to_vec(),
        _ => return None,
    };
    super::list::moment(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &[u8] = include_bytes!("../../tests/server/tls/one.crt.der");
    const TWO: &[u8] = include_bytes!("../../tests/server/tls/two.crt.der");
    const ISSUED: &[u8] = include_bytes!("../../tests/server/tls/issued.crt.der");
    const CA: &[u8] = include_bytes!("../../tests/server/tls/ca.crt.der");
    const FINGERPRINT: &str = "E3:C6:0B:D7:F5:82:18:32:FC:32:D5:5D:CF:BC:A6:5F:15:DB:16:04:39:9E:60:CE:AC:81:74:77:89:01:42:AC";

    fn judge(judge: &Judge, certificate: &[u8], name: &str) -> bool {
        let name = ServerName::try_from(name.to_owned()).unwrap();
        let der = CertificateDer::from(certificate);
        judge
            .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
            .is_ok()
    }

    /// Somebody who trusts only the authority of the tests.
    fn trusting() -> Arc<WebPkiServerVerifier> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(CA)).unwrap();
        WebPkiServerVerifier::builder_with_provider(roots.into(), provider())
            .build()
            .unwrap()
    }

    #[test]
    fn a_certificate_tells_who_it_is() {
        let judged = Judge::new(Some(trusting()), None);
        assert!(!judge(&judged, ONE, "ftp.example.com"));
        let seen = judged.shown().unwrap();
        assert_eq!(
            (&*seen.to, &*seen.by),
            ("ftp.example.com", "ftp.example.com")
        );
        assert!(seen.is_own);
        assert_eq!(seen.fingerprint, FINGERPRINT);
        assert_eq!(seen.until, Some(2_429_423_380));
        assert_eq!(seen.why, "Windows does not know who made it");
    }

    #[test]
    fn whoever_windows_trusts_needs_no_question() {
        let judged = Judge::new(Some(trusting()), None);
        assert!(judge(&judged, ISSUED, "other.example.com"));
        assert_eq!(judged.shown(), None);
        // But only under its own name.
        assert!(!judge(&judged, ISSUED, "ftp.example.com"));
        let seen = judged.shown().unwrap();
        assert_eq!(seen.why, "It belongs to a server with another name");
        assert_eq!((&*seen.by, seen.is_own), ("RMote test authority", false));
    }

    #[test]
    fn only_the_allowed_one_passes() {
        let judged = Judge::new(None, Some(FINGERPRINT.to_owned()));
        assert!(judge(&judged, ONE, "127.0.0.1"));
        assert!(!judge(&judged, TWO, "127.0.0.1"));
        assert_ne!(judged.shown().unwrap().fingerprint, FINGERPRINT);
    }

    #[test]
    fn odd_certificates_are_no_harm() {
        for end in 0..ONE.len() {
            let _ = read(&ONE[..end]);
        }
        for ix in 0..ONE.len() {
            let mut odd = ONE.to_vec();
            odd[ix] ^= 0xff;
            let _ = read(&odd);
        }
    }
}
