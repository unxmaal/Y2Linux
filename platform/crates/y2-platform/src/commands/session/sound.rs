//! Sound for an isolated app. It plays PCM; everything that decides how loud that is belongs to the
//! session: the lowest headphone level, a volume with a ceiling, and which output is on.
// SPDX-License-Identifier: GPL-2.0-only
use crate::reply::{atomic_json, Failure};
use serde::{Deserialize, Serialize};
use y2p_core::{command, Root};

const RECORD: &str = "/data/system/platform/app-sound.json";
const CARD: &str = "Y2Audio";
/// The DAC's Master: 255 is 0 dB, each step 0.5 dB.
const MASTER_FULL: i32 = 255;
/// The loudest an app gets, in Master steps below full: 10 dB at the lowest headphone level (Reborn
/// plays there up to full), 3 dB on the speaker as Reborn does.
const HEADPHONES_BELOW: i32 = 20;
const SPEAKER_BELOW: i32 = 6;
const FIRST_VOLUME: i32 = 40;

#[derive(Serialize, Deserialize)]
struct Record {
    schema: u32,
    volume: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Output {
    Headphones,
    /// Plays the left channel only.
    Speaker,
}

/// The answer to `sound` and `volume`.
#[derive(Debug, Serialize)]
pub struct Heard {
    ok: bool,
    /// 0 to 100.
    volume: i32,
    output: Option<Output>,
}

pub struct Sound {
    root: Root,
    volume: i32,
    kept: i32,
    output: Option<Output>,
}

impl Sound {
    pub fn new(root: &Root) -> Self {
        let kept = root
            .json(RECORD)
            .and_then(|value| serde_json::from_value::<Record>(value).ok())
            .map_or(FIRST_VOLUME, |record| record.volume.clamp(0, 100));
        Self {
            root: root.clone(),
            volume: kept,
            kept,
            output: None,
        }
    }

    fn set(&self, control: &str, value: &str) -> bool {
        let name = format!("name={control}");
        let argv = ["/usr/bin/amixer", "-q", "-c", CARD, "cset", &name, value];
        command::run(&self.root, &argv, 2.0).ok
    }

    fn set_master(&self, output: Output) -> bool {
        let below = match output {
            Output::Headphones => HEADPHONES_BELOW,
            Output::Speaker => SPEAKER_BELOW,
        };
        // As Reborn's scale: 0.6 dB a step; the lowest is silence.
        let steps = if self.volume == 0 {
            0
        } else {
            (MASTER_FULL - below - (100 - self.volume) * 6 / 5).max(0)
        };
        self.set("Master Playback Volume", &format!("{steps},{steps}"))
    }

    /// The outputs off, as they are between songs.
    fn quiet(&mut self) -> bool {
        self.output = None;
        let headphones = self.set("Headphone Switch", "off");
        self.set("Speaker Switch", "off") && headphones
    }

    /// `sound`: the output that fits now, at the app's volume. The level and the volume are set
    /// before the output is on; one that can't be set leaves it off.
    pub fn start(&mut self) -> Heard {
        // "state=0 empty_reads=…"; -1, or no answer, is the quieter one of the two.
        let jack = self.root.read("/run/y2/hardware/headphone-state");
        let output = if jack.is_some_and(|jack| jack.split_whitespace().next() == Some("state=0")) {
            Output::Speaker
        } else {
            Output::Headphones
        };
        if self.output != Some(output) {
            let pin = match output {
                Output::Headphones => "Headphone Switch",
                Output::Speaker => "Speaker Switch",
            };
            let ready =
                self.quiet() && self.set("HP Output Level", "Low") && self.set_master(output);
            self.output = (ready && self.set(pin, "on")).then_some(output);
        }
        self.heard()
    }

    /// `sound_off`: it plays nothing for now; the amplifier rests.
    pub fn stop(&mut self) -> Heard {
        if self.output.is_some() {
            self.quiet();
        }
        self.heard()
    }

    /// `volume`: louder or quieter by `change` steps of 100.
    pub fn change(&mut self, change: i32) -> Heard {
        let wanted = self.volume.saturating_add(change).clamp(0, 100);
        let before = std::mem::replace(&mut self.volume, wanted);
        if let Some(output) = self.output.filter(|_| wanted != before) {
            if !self.set_master(output) {
                self.volume = before;
            }
        }
        self.heard()
    }

    fn heard(&self) -> Heard {
        Heard {
            ok: true,
            volume: self.volume,
            output: self.output,
        }
    }

    /// The app is gone: the outputs off, its volume kept for the next one.
    pub fn end(mut self) -> Result<(), Failure> {
        self.stop();
        if self.volume == self.kept {
            return Ok(());
        }
        let record = Record {
            schema: 1,
            volume: self.volume,
        };
        atomic_json(&self.root.path(RECORD), &record, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Fixture;
    use y2p_core::command::{Outcome, Scripted};

    fn done(ok: bool) -> Outcome {
        Outcome {
            ok,
            reason: None,
            output: None,
        }
    }

    /// The controls set, in order, as "name value".
    fn set(root: &Root) -> Vec<String> {
        let calls = root.calls().into_iter();
        calls
            .map(|(argv, _)| format!("{} {}", argv[5].trim_start_matches("name="), argv[6]))
            .collect()
    }

    #[test]
    fn an_output_goes_on_last_and_never_loud() {
        let fixture = Fixture::new();
        fixture.mkdir("/data/system/platform").put(
            "/run/y2/hardware/headphone-state",
            "state=1 empty_reads=4 speaker_offs=0\n",
        );
        let root = Root::fixture(fixture.path("/"))
            .with_runner(std::sync::Arc::new(Scripted::responding(|_, _| done(true))));
        let mut sound = Sound::new(&root);
        assert_eq!(sound.start().output, Some(Output::Headphones));
        assert_eq!(
            set(&root),
            [
                "Headphone Switch off",
                "Speaker Switch off",
                "HP Output Level Low",
                "Master Playback Volume 163,163",
                "Headphone Switch on"
            ]
        );
        sound.start();
        assert_eq!(set(&root).len(), 5, "it is on already");
        assert_eq!(sound.change(i32::MAX).volume, 100);
        assert_eq!(
            set(&root)[5],
            "Master Playback Volume 235,235",
            "the ceiling"
        );
        assert_eq!(sound.change(i32::MIN).volume, 0);
        assert_eq!(set(&root)[6], "Master Playback Volume 0,0");
        sound.change(30);
        sound.end().ok().unwrap();
        assert_eq!(
            set(&root)[8..],
            ["Headphone Switch off", "Speaker Switch off"]
        );
        assert_eq!(Sound::new(&root).volume, 30, "kept for the next app");
    }

    #[test]
    fn the_speaker_plays_when_nothing_is_plugged_in_and_rests_when_told() {
        let fixture = Fixture::new();
        fixture.put(
            "/run/y2/hardware/headphone-state",
            "state=0 empty_reads=4 speaker_offs=0\n",
        );
        let root = Root::fixture(fixture.path("/"))
            .with_runner(std::sync::Arc::new(Scripted::responding(|_, _| done(true))));
        let mut sound = Sound::new(&root);
        assert_eq!(sound.start().output, Some(Output::Speaker));
        assert_eq!(
            set(&root)[3..],
            ["Master Playback Volume 177,177", "Speaker Switch on"]
        );
        // Plugged in: the headphones, and the speaker is off before.
        fixture.put(
            "/run/y2/hardware/headphone-state",
            "state=1 empty_reads=5\n",
        );
        assert_eq!(sound.start().output, Some(Output::Headphones));
        assert_eq!(set(&root)[6], "Speaker Switch off");
        assert_eq!(sound.stop().output, None);
        assert_eq!(
            set(&root)[10..],
            ["Headphone Switch off", "Speaker Switch off"]
        );
        sound.stop();
        assert_eq!(set(&root).len(), 12, "it is off already");
    }

    #[test]
    fn a_volume_that_cannot_be_set_leaves_the_output_off() {
        let fixture = Fixture::new();
        fixture.put(
            "/run/y2/hardware/headphone-state",
            "state=0 empty_reads=4 speaker_offs=0\n",
        );
        let root = Root::fixture(fixture.path("/")).with_runner(std::sync::Arc::new(
            Scripted::responding(|argv, _| done(!argv[5].contains("Master"))),
        ));
        let mut sound = Sound::new(&root);
        assert_eq!(sound.start().output, None);
        assert!(!set(&root).iter().any(|s| s.ends_with(" on")));
    }
}
