//! What Reborn may ask of `wpa_supplicant`, as one fixed list: Reborn sends a [`Request`] to
//! [`SOCKET`], and a root daemon writes the command. The sender is not trusted: whoever may write
//! to the supplicant's own sockets can make a root process open files of its choice.
// SPDX-License-Identifier: MIT
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, time::Duration};

/// Where the platform listens.
pub const SOCKET: &str = "/run/y2/wifi.sock";
/// The longest request in bytes, with its newline. Answers may be longer.
pub const MAX_REQUEST: usize = 4096;
/// The most networks there may be.
pub const MAX_NETWORKS: usize = 128;

/// The name of a network: 1 to 32 bytes of any value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Name(Vec<u8>);

impl TryFrom<Vec<u8>> for Name {
    type Error = &'static str;

    fn try_from(_name: Vec<u8>) -> Result<Name, Self::Error> {
        todo!()
    }
}

/// The password of a network: 8 to 63 bytes without control characters. `Debug` does not show it.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Password(String);

impl TryFrom<String> for Password {
    type Error = &'static str;

    fn try_from(_password: String) -> Result<Password, Self::Error> {
        todo!()
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, _: &mut fmt::Formatter) -> fmt::Result {
        todo!()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Ping,
    Status,
    Scan,
    ScanResults,
    ListNetworks,
    NetworkName { id: u32 },
    AddNetwork,
    SetName { id: u32, name: Name },
    SetHidden { id: u32 },
    SetOpen { id: u32 },
    SetPassword { id: u32, password: Password },
    Select { id: u32 },
    Remove { id: u32 },
    EnableAll,
    Disconnect,
    Save,
    Watch,
}

impl Serialize for Request {
    fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        todo!()
    }
}

impl<'de> Deserialize<'de> for Request {
    fn deserialize<D: Deserializer<'de>>(_: D) -> Result<Request, D::Error> {
        todo!()
    }
}

impl Request {
    /// What the supplicant is sent, one after the other.
    pub fn commands(&self) -> Vec<String> {
        todo!()
    }

    /// How long the answer to each command may take.
    pub fn limit(&self) -> Duration {
        todo!()
    }
}

/// The answer to a request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub ok: bool,
    /// What the supplicant said, unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Why there is no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What a connection carries after the answer to [`Request::Watch`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub event: String,
}

#[cfg(test)]
#[path = "wifi_tests.rs"]
mod wifi_tests;
