//! Canonical, bounded launch metadata. No owner credential, PID or URL.

use super::Error;
use std::{fmt::Write, fs::File, net::SocketAddr, os::unix::fs::FileExt};

/// Public boot identity. Not proof of server authenticity.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct BootId(String);

impl BootId {
    pub(crate) fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(hex(&bytes))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn server_version(&self) -> String {
        format!(
            "northd/{}+instance.{}",
            env!("CARGO_PKG_VERSION"),
            self.as_str()
        )
    }
}

/// Discovery only. Never use or log the token as an owner credential.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct DiscoveryToken(String);

impl DiscoveryToken {
    pub(crate) fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(hex(&bytes))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut result = String::new();
    for byte in bytes {
        // Writing formatted bytes into a String is infallible.
        let _ = write!(result, "{byte:02x}");
    }
    result
}

fn decode<const N: usize>(value: &str) -> Result<[u8; N], Error> {
    let mut bytes = [0_u8; N];
    let mut chars = value.chars();
    for byte in &mut bytes {
        let mut digit = || {
            chars
                .next()
                .and_then(|c| c.to_digit(16))
                .ok_or(Error::Invalid)
        };
        *byte = u8::try_from((digit()? << 4) | digit()?).map_err(|_| Error::Invalid)?;
    }
    if chars.next().is_some() {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

/// One exact endpoint, boot identity and independently derived discovery token.
#[derive(Eq, PartialEq)]
pub(crate) struct Locator {
    address: SocketAddr,
    boot: BootId,
    token: DiscoveryToken,
}

impl Locator {
    pub(crate) fn new(
        address: SocketAddr,
        boot: BootId,
        token: DiscoveryToken,
    ) -> Result<Self, Error> {
        if !address.ip().is_loopback()
            || address.port() == 0
            || matches!(address, SocketAddr::V6(a) if a.scope_id() != 0 || a.flowinfo() != 0)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            address,
            boot,
            token,
        })
    }

    pub(crate) fn address(&self) -> SocketAddr {
        self.address
    }

    pub(crate) fn boot(&self) -> &BootId {
        &self.boot
    }

    pub(crate) fn token(&self) -> &DiscoveryToken {
        &self.token
    }

    pub(crate) fn encode(&self) -> String {
        format!(
            "north.instance v1\naddress={}\nboot={}\ntoken={}\n",
            self.address(),
            self.boot().as_str(),
            self.token().as_str()
        )
    }

    /// Positional reads leave the writer offset alone. A daemon holding the
    /// lock can initialize an empty file; an observer cannot use one.
    pub(crate) fn read(file: &File) -> Result<Option<Self>, Error> {
        let size = usize::try_from(file.metadata()?.len()).map_err(|_| Error::Invalid)?;
        let mut buffer = [0_u8; 512];
        let bytes = buffer.get_mut(..size).ok_or(Error::Invalid)?;
        file.read_exact_at(bytes, 0)?;
        if file.metadata()?.len() != u64::try_from(size).map_err(|_| Error::Invalid)? {
            return Err(Error::Changed);
        }
        if bytes.is_empty() {
            return Ok(None);
        }
        Self::parse(std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?).map(Some)
    }

    fn parse(input: &str) -> Result<Self, Error> {
        let mut lines = input.lines();
        if lines.next() != Some("north.instance v1") {
            return Err(Error::Invalid);
        }
        let mut field = |prefix: &str| {
            lines
                .next()
                .and_then(|line| line.strip_prefix(prefix))
                .ok_or(Error::Invalid)
        };
        let address = field("address=")?.parse().map_err(|_| Error::Invalid)?;
        let boot = BootId::from_bytes(decode(field("boot=")?)?);
        let token = DiscoveryToken::from_bytes(decode(field("token=")?)?);
        let value = Self::new(address, boot, token)?;
        if input != value.encode() {
            return Err(Error::Invalid);
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_canonical_local_record_is_valid() {
        let boot = "ab".repeat(16);
        let token = "cd".repeat(32);
        let valid =
            format!("north.instance v1\naddress=127.0.0.1:1234\nboot={boot}\ntoken={token}\n");
        let locator = Locator::parse(&valid).unwrap();
        assert_eq!(locator.encode(), valid);
        assert_eq!(
            locator.boot().server_version(),
            format!("northd/{}+instance.{boot}", env!("CARGO_PKG_VERSION"))
        );
        for bad in [
            valid.replace("127.0.0.1", "192.0.2.1"),
            valid.replace("127.0.0.1", "localhost"),
            valid.replace("1234", "0"),
            valid.replace("1234", "01234"),
            valid.replace("v1", "v2"),
            valid.replace("ab", "AB"),
            valid.replace("cd", "0"),
            valid.trim_end().to_owned(),
            format!("{valid}boot={boot}\n"),
            format!("{valid}pid=1\n"),
        ] {
            assert!(Locator::parse(&bad).is_err());
        }
        assert!(Locator::parse(&valid.replace("127.0.0.1", "[::1]")).is_ok());
    }
}
