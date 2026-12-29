//! What the audio engine is doing, for Settings and the tray to show.

use suzu_core::EngineStatus;
use suzu_setup::install::Link;
use suzu_setup::process;

use crate::setup::Job;
use crate::store::Store;

#[derive(Clone, Debug, PartialEq)]
pub enum Engine {
    /// This output does not use it.
    Missing,
    /// This output used it, until Windows or a driver reset its settings.
    Reset,
    /// Windows refuses to load it.
    Protected,
    /// Windows leaves out all effects on this output.
    EffectsOff,
    /// It starts together with the sound.
    Ready,
    Running(EngineStatus),
}

impl Engine {
    /// `link` is how Windows is set up for `output`.
    pub fn read(store: &Store, output: Option<&str>, link: fn(&str) -> Link) -> Self {
        let Some(output) = output else {
            return Self::Missing;
        };
        match link(output) {
            Link::Missing => return Self::Missing,
            Link::Reset => return Self::Reset,
            Link::Protected => return Self::Protected,
            Link::EffectsOff => return Self::EffectsOff,
            Link::Connected => {}
        }
        match store.read_status(output) {
            // The file still says so after Windows' audio process has crashed.
            Some(status) if status.running && process::exists(status.process) => {
                Self::Running(status)
            }
            _ => Self::Ready,
        }
    }

    pub fn details(&self) -> String {
        match self {
            Self::Missing => {
                "Not installed on this output. Changes are saved, but not heard.".into()
            }
            Self::Reset => "Windows or a driver has reset this output's settings".into(),
            Self::Protected => {
                "Windows' audio protection is on again, so the engine can't load".into()
            }
            Self::EffectsOff => {
                "Audio enhancements are off for this output in Windows' settings".into()
            }
            Self::Ready => "Ready. Starts when something plays on this output.".into(),
            Self::Running(EngineStatus {
                error: Some(error), ..
            }) => format!("Plays without EQ: {error}"),
            Self::Running(status) => format!(
                "Running at {} kHz, version {}",
                status.sample_rate / 1000.0,
                status.version
            ),
        }
    }

    /// What Settings offers to do about it.
    pub fn job(&self) -> Job {
        match self {
            Self::Missing => Job::Install,
            Self::Reset | Self::Protected | Self::EffectsOff => Job::Repair,
            Self::Ready | Self::Running(_) => Job::Uninstall,
        }
    }

    /// Why the EQ is not heard, if it is not.
    pub fn problem(&self) -> Option<&'static str> {
        match self {
            Self::Missing => Some("Not installed"),
            Self::Reset | Self::Protected => Some("Needs repair"),
            Self::EffectsOff => Some("Blocked by Windows"),
            Self::Running(status) if status.error.is_some() => Some("Can't read the EQ"),
            Self::Ready | Self::Running(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{DAC, TempDir, status, store_in, write_status};

    #[test]
    fn the_link_and_the_status_file_decide() {
        let dir = TempDir::new();
        let store = store_in(&dir);
        let read = |link| Engine::read(&store, Some(DAC), link);
        let connected: fn(&str) -> Link = |_| Link::Connected;

        assert_eq!(Engine::read(&store, None, connected), Engine::Missing);
        assert_eq!(read(connected), Engine::Ready, "it has never run");
        write_status(&dir, &status());
        assert_eq!(read(connected), Engine::Running(status()));
        assert_eq!(read(connected).problem(), None);
        assert_eq!(
            read(connected).details(),
            "Running at 192 kHz, version 0.1.0"
        );

        // An old file means nothing once Windows no longer loads the engine.
        assert_eq!(read(|_| Link::Missing), Engine::Missing);
        assert_eq!(read(|_| Link::Reset), Engine::Reset);
        assert_eq!(read(|_| Link::Protected), Engine::Protected);
        assert_eq!(read(|_| Link::EffectsOff), Engine::EffectsOff);
        assert_eq!(read(|_| Link::Missing).problem(), Some("Not installed"));

        let mut now = status();
        now.error = Some("there is no active.toml".into());
        write_status(&dir, &now);
        assert_eq!(read(connected).problem(), Some("Can't read the EQ"));
        now.running = false;
        write_status(&dir, &now);
        assert_eq!(read(connected), Engine::Ready);
        // Process IDs are multiples of four, so this one never exists.
        let mut crashed = status();
        crashed.process = u32::MAX - 1;
        write_status(&dir, &crashed);
        assert_eq!(read(connected), Engine::Ready);

        std::fs::write(
            dir.path().join(format!("live/status-{}.toml", &DAC[17..])),
            "?",
        )
        .unwrap();
        assert_eq!(read(connected), Engine::Ready, "junk is ignored");
    }

    /// Only reads. For a look at the PC this runs on:
    /// `cargo test -p suzu-eq on_this_pc -- --ignored --nocapture`
    #[test]
    #[ignore = "depends on this PC"]
    fn on_this_pc() {
        let store = crate::store();
        let output = store.read_state().and_then(|state| state.device);
        let engine = Engine::read(&store, output.as_deref(), suzu_setup::install::link);
        println!("{output:?}: {:?}, {}", engine.problem(), engine.details());
    }
}
