//! What Reborn may ask the platform to do, as one fixed list: Reborn sends a [`Request`] to
//! [`SOCKET`], and a root daemon runs its command line. The sender is not trusted: a command line is
//! made of fixed words and integers only, and anything not on the list is refused.
// SPDX-License-Identifier: MIT
use crate::sleep::AwakeReason;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::time::Duration;

/// Where the platform listens.
pub const SOCKET: &str = "/run/y2/request.sock";
/// The longest request in bytes.
pub const MAX_REQUEST: usize = 1024;

/// Where a report is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveTo {
    Internal,
    Sd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LdacQuality {
    Mobile,
    Standard,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AacQuality {
    Standard,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnOff {
    On,
    Off,
}

/// One codec setting and its new value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecSetting {
    LdacQuality(LdacQuality),
    AacQuality(AacQuality),
    SbcAbr(OnOff),
    AacAbr(OnOff),
    LdacAbr(OnOff),
}

/// The name of an audio output: at most 32 printable ASCII characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output(String);

impl TryFrom<String> for Output {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Output, Self::Error> {
        Ok(Output(name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Status,
    StatusWifi,
    Capabilities,
    Health,
    ReportStatus,
    ReportNewId,
    ReportEnable,
    ReportDisable,
    ReportSend,
    ReportSave { to: SaveTo },
    UpdateCheck,
    UpdateStage { sequence: Option<i64> },
    UpdateApply,
    UpdateCancel,
    UpdateRollback,
    ExportState,
    ExportDiagnostics,
    Codec { setting: CodecSetting },
    Sleep,
    InternalMediaSetup,
    MediaRepair,
    MediaWrite { release: bool },
    UsbSdDisk { on: bool },
    BenchStorage,
    BenchLibrary,
    TimeSet { epoch: i64 },
    Awake { reason: AwakeReason, output: Output },
    Ready,
    StopDownload,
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
    /// The arguments for `y2-platform`; none for what the daemon does itself.
    pub fn command(&self) -> Option<Vec<String>> {
        todo!()
    }

    /// How long it may take.
    pub fn limit(&self) -> Duration {
        todo!()
    }
}

/// The answer to a request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The command's exit code, if it ran to its end.
    pub exit: Option<i32>,
    /// Why there is no result.
    pub failure: Option<String>,
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod request_tests;
