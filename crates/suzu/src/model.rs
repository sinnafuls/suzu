//! Profiles, drafts, undo, A/B and the chosen output. No drawing code.

use std::collections::HashMap;
use std::io;

use suzu_core::{Eq, Import, Preamp};
use suzu_setup::OutputDevice;

use crate::live::DeviceEq;
use crate::store::{Profile, Source, State, Store, new_id};

const DEFAULT_RATE: f64 = 48_000.0;
const UNDO_LIMIT: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The current EQ.
    A,
    /// The saved profile.
    B,
}

struct History {
    undo: Vec<Eq>,
    redo: Vec<Eq>,
    /// The EQ after the last finished step.
    base: Eq,
}

pub struct Model {
    store: Store,
    pub profiles: Vec<Profile>,
    pub state: State,
    pub devices: Vec<OutputDevice>,
    history: HashMap<String, History>,
    flat: Eq,
    compare: Option<Side>,
    /// Heard and drawn instead of the current EQ, but never stored.
    preview: Option<Eq>,
    /// The shared state when it was last read or written.
    base: State,
    /// What was last written for the engine.
    sent: Option<Vec<DeviceEq>>,
}

impl Model {
    /// Also returns the names of files that could not be read.
    pub fn load(store: Store) -> (Self, Vec<String>) {
        let loaded = store.load();
        let mut model = Self {
            store,
            profiles: loaded.profiles,
            base: loaded.state.clone(),
            state: loaded.state,
            devices: Vec::new(),
            history: HashMap::new(),
            flat: Eq::default(),
            compare: None,
            preview: None,
            sent: None,
        };
        model.sort();
        (model, loaded.unreadable)
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    fn sort(&mut self) {
        self.profiles
            .sort_by_cached_key(|p| (p.iem.to_lowercase(), p.name.to_lowercase(), p.id.clone()));
    }

    // Output device

    /// Takes a fresh device list. Picks the default output the first time.
    pub fn set_devices(&mut self, devices: Vec<OutputDevice>) {
        self.devices = devices;
        for device in &self.devices {
            if let Some(known) = self.state.devices.get_mut(&device.id) {
                known.name = device.name.clone();
                known.sample_rate = device.sample_rate.or(known.sample_rate);
            }
        }
        if self.state.device.is_none()
            && let Some(device) = self.devices.iter().find(|d| d.is_default)
        {
            let id = device.id.clone();
            self.select_device(&id);
        }
    }

    /// Switches to an output and the profile last used on it.
    pub fn select_device(&mut self, id: &str) {
        self.settle();
        self.stop_listening();
        if let Some(device) = self.devices.iter().find(|d| d.id == id) {
            let entry = self.state.devices.entry(id.to_owned()).or_default();
            entry.name = device.name.clone();
            entry.sample_rate = device.sample_rate.or(entry.sample_rate);
        }
        self.state.device = Some(id.to_owned());
    }

    pub fn device_name(&self) -> &str {
        let known = self.state.device.as_ref();
        known
            .and_then(|id| self.state.devices.get(id))
            .filter(|d| !d.name.is_empty())
            .map_or("No output", |d| &d.name)
    }

    pub fn device_connected(&self) -> bool {
        self.devices
            .iter()
            .any(|d| d.connected && Some(&d.id) == self.state.device.as_ref())
    }

    /// The chosen output's rate, or 48 kHz until it is known.
    pub fn sample_rate(&self) -> f64 {
        let known = self.state.device.as_ref();
        usable_rate(
            known
                .and_then(|id| self.state.devices.get(id))
                .and_then(|d| d.sample_rate),
        )
    }

    // Current profile

    fn active_id(&self) -> Option<&str> {
        self.state.in_use().1
    }

    /// `None` means Flat.
    pub fn active(&self) -> Option<&Profile> {
        let id = self.active_id()?;
        self.profiles.iter().find(|p| p.id == id)
    }

    fn active_mut(&mut self) -> Option<&mut Profile> {
        let id = self.active_id()?.to_owned();
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    /// Switches profile. Unsaved changes stay on the old one as a draft.
    pub fn select_profile(&mut self, id: Option<&str>) -> io::Result<()> {
        self.settle();
        self.stop_listening();
        let result = self.save_active();
        let device = self.state.device.clone().unwrap_or_default();
        // Without any output there is still something to edit.
        self.state.device = Some(device.clone());
        self.state.devices.entry(device).or_default().profile = id.map(str::to_owned);
        result
    }

    /// For the tray: selects a profile without writing any, since the window
    /// may be changing them.
    pub fn switch_to(&mut self, id: Option<&str>) {
        if id.is_some_and(|id| !self.profiles.iter().any(|p| p.id == id)) {
            return;
        }
        let device = self.state.device.get_or_insert_default().clone();
        self.state.devices.entry(device).or_default().profile = id.map(str::to_owned);
    }

    /// The EQ being edited: the draft, or the saved profile, or Flat.
    pub fn current(&self) -> &Eq {
        self.active().map_or(&self.flat, Profile::current)
    }

    /// The EQ to draw. During B it is the saved one.
    pub fn shown(&self) -> &Eq {
        if let Some(preview) = &self.preview {
            return preview;
        }
        match (self.compare, self.active()) {
            (Some(Side::B), Some(profile)) => &profile.saved,
            _ => self.current(),
        }
    }

    pub fn can_edit(&self) -> bool {
        self.active().is_some() && self.compare != Some(Side::B) && self.preview.is_none()
    }

    pub fn is_dirty(&self) -> bool {
        self.active().is_some_and(|p| p.draft.is_some())
    }

    /// Replaces the EQ being edited. Ignored for Flat, for B, and for values
    /// out of range.
    pub fn set_current(&mut self, eq: Eq) {
        if !self.can_edit() || eq == *self.current() || eq.validate().is_err() {
            return;
        }
        let before = self.current().clone();
        let Some(profile) = self.active_mut() else {
            return;
        };
        profile.draft = (eq != profile.saved).then_some(eq);
        let id = profile.id.clone();
        self.history.entry(id).or_insert_with(|| History {
            undo: Vec::new(),
            redo: Vec::new(),
            base: before,
        });
        self.compare = None;
    }

    /// Ends the current gesture, making everything since the last call one undo
    /// step. Returns whether there was anything to end.
    pub fn settle(&mut self) -> bool {
        let current = self.current().clone();
        let Some(history) = self
            .active_id()
            .map(str::to_owned)
            .and_then(|id| self.history.get_mut(&id))
        else {
            return false;
        };
        if history.base == current {
            return false;
        }
        history
            .undo
            .push(std::mem::replace(&mut history.base, current));
        history.redo.clear();
        if history.undo.len() > UNDO_LIMIT {
            history.undo.remove(0);
        }
        true
    }

    pub fn undo(&mut self) {
        self.step(|h| (&mut h.undo, &mut h.redo));
    }

    pub fn redo(&mut self) {
        self.step(|h| (&mut h.redo, &mut h.undo));
    }

    fn step(&mut self, stacks: impl Fn(&mut History) -> (&mut Vec<Eq>, &mut Vec<Eq>)) {
        if !self.can_edit() {
            return;
        }
        self.settle();
        let Some(id) = self.active_id().map(str::to_owned) else {
            return;
        };
        let Some(history) = self.history.get_mut(&id) else {
            return;
        };
        let Some(target) = stacks(history).0.pop() else {
            return;
        };
        let old = std::mem::replace(&mut history.base, target.clone());
        stacks(history).1.push(old);
        self.set_current(target);
    }

    // A/B

    pub fn side(&self) -> Side {
        self.compare.unwrap_or(Side::A)
    }

    pub fn compare(&mut self, side: Side) {
        self.settle();
        if self.is_previewing() {
            return;
        }
        // Plain A only becomes level-matched once B has been heard.
        if self.is_dirty() && (self.compare.is_some() || side == Side::B) {
            self.compare = Some(side);
        }
    }

    // Preview

    /// Plays an EQ in place of the current one, or stops doing so. Nothing
    /// about the profiles changes either way.
    pub fn set_preview(&mut self, eq: Option<Eq>) {
        self.settle();
        self.stop_listening();
        self.preview = eq.filter(|eq| eq.validate().is_ok());
    }

    pub fn is_previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Ends A/B and any preview.
    fn stop_listening(&mut self) {
        self.compare = None;
        self.preview = None;
    }

    // Sharing with the other process

    pub fn needs_sync(&self) -> bool {
        self.state != self.base || self.sent.as_ref() != Some(&self.outputs())
    }

    pub fn show_tray_changed(&self) -> bool {
        self.state.show_tray != self.base.show_tray
    }

    /// Takes in what the other process changed, then writes the shared state
    /// and the live EQ. Returns whether it switched the profile or output.
    pub fn sync(&mut self) -> io::Result<bool> {
        let _lock = self.store.lock()?;
        let disk = self.store.read_state();
        let merged = match &disk {
            Some(disk) => self.state.merge(&self.base, disk),
            None => self.state.clone(),
        };
        let moved = merged.in_use() != self.state.in_use();
        if moved {
            // Keep unsaved changes on the profile we are leaving.
            self.settle();
            self.save_active()?;
            self.stop_listening();
        }
        self.state = merged;
        if disk.as_ref() != Some(&self.state) {
            self.store.save_state(&self.state)?;
        }
        self.base = self.state.clone();
        let outputs = self.outputs();
        self.store.write_live(&outputs)?;
        self.sent = Some(outputs);
        Ok(moved)
    }

    // Sound

    /// What each known output should play.
    pub fn outputs(&self) -> Vec<DeviceEq> {
        let devices = self.state.devices.iter().filter(|(id, _)| !id.is_empty());
        devices
            .map(|(id, device)| {
                let rate = usable_rate(device.sample_rate);
                let profile = self
                    .profiles
                    .iter()
                    .find(|p| Some(&p.id) == device.profile.as_ref());
                let mut eq = profile.map_or(&self.flat, Profile::current);
                if let Some(preview) = &self.preview
                    && Some(id) == self.state.device.as_ref()
                {
                    eq = preview;
                }
                let mut preamp_db = eq.preamp_db(rate).unwrap_or(0.0);
                if let (Some(side), Some(profile), true) = (
                    self.compare,
                    profile,
                    Some(id) == self.state.device.as_ref(),
                ) {
                    preamp_db = preamp_db.min(profile.saved.preamp_db(rate).unwrap_or(0.0));
                    if side == Side::B {
                        eq = &profile.saved;
                    }
                }
                if !self.state.eq_on {
                    eq = &self.flat;
                    preamp_db = 0.0;
                }
                DeviceEq {
                    device: id.clone(),
                    bands: eq.bands.clone(),
                    preamp_db,
                }
            })
            .collect()
    }

    // Managing profiles

    /// Creates a profile and switches to it. Never replaces another one.
    pub fn create(&mut self, iem: &str, name: &str, eq: Eq) -> io::Result<()> {
        self.create_from(iem, name, eq, None)
    }

    pub fn create_from(
        &mut self,
        iem: &str,
        name: &str,
        eq: Eq,
        source: Option<Source>,
    ) -> io::Result<()> {
        let profile = Profile {
            id: new_id(iem, name, &self.profiles),
            name: name.trim().to_owned(),
            iem: iem.trim().to_owned(),
            notes: String::new(),
            saved: eq,
            draft: None,
            source,
        };
        self.store.save_profile(&profile)?;
        let id = profile.id.clone();
        self.profiles.push(profile);
        self.sort();
        self.select_profile(Some(&id))
    }

    /// Copies a profile as it sounds now, including unsaved changes.
    pub fn duplicate(&mut self, id: &str) -> io::Result<()> {
        let Some(profile) = self.profiles.iter().find(|p| p.id == id).cloned() else {
            return Ok(());
        };
        let name = format!("{} copy", profile.name);
        let eq = profile.current().clone();
        self.create_from(&profile.iem, &name, eq, profile.source)
    }

    /// Goes back to the bands AutoEq gave, as an unsaved change.
    pub fn reset_to_source(&mut self, id: &str) -> io::Result<()> {
        let source = self.profiles.iter().find(|p| p.id == id);
        let Some(original) = source
            .and_then(|p| p.source.as_ref())
            .map(|s| s.original.clone())
        else {
            return Ok(());
        };
        self.select_profile(Some(id))?;
        self.set_current(original);
        self.settle();
        self.save_active()
    }

    pub fn rename(&mut self, id: &str, iem: &str, name: &str) -> io::Result<()> {
        if let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) {
            profile.iem = iem.trim().to_owned();
            profile.name = name.trim().to_owned();
            self.store.save_profile(profile)?;
        }
        self.sort();
        Ok(())
    }

    /// Returns the profile, for [`Self::restore`].
    pub fn delete(&mut self, id: &str) -> io::Result<Option<Profile>> {
        let Some(index) = self.profiles.iter().position(|p| p.id == id) else {
            return Ok(None);
        };
        self.store.delete_profile(id)?;
        if self.active_id() == Some(id) {
            self.stop_listening();
        }
        // Outputs keep the ID: they fall back to Flat, and an undo brings back
        // the profile where it was in use.
        Ok(Some(self.profiles.remove(index)))
    }

    pub fn restore(&mut self, profile: Profile) -> io::Result<()> {
        self.store.save_profile(&profile)?;
        self.profiles.push(profile);
        self.sort();
        Ok(())
    }

    /// Makes the current EQ the saved one.
    pub fn save(&mut self) -> io::Result<()> {
        self.settle();
        self.stop_listening();
        let Some(mut profile) = self.active().cloned() else {
            return Ok(());
        };
        if let Some(draft) = profile.draft.take() {
            profile.saved = draft;
            // The draft stays if this fails.
            self.store.save_profile(&profile)?;
            if let Some(active) = self.active_mut() {
                *active = profile;
            }
        }
        Ok(())
    }

    /// Writes the active profile with its draft.
    pub fn save_active(&self) -> io::Result<()> {
        self.active().map_or(Ok(()), |p| self.store.save_profile(p))
    }

    pub fn iems(&self) -> Vec<String> {
        let mut iems: Vec<String> = self.profiles.iter().map(|p| p.iem.clone()).collect();
        iems.dedup();
        iems.retain(|iem| !iem.is_empty());
        iems
    }
}

fn usable_rate(rate: Option<f64>) -> f64 {
    rate.filter(|r| suzu_core::SAMPLE_RATE_RANGE.contains(r))
        .unwrap_or(DEFAULT_RATE)
}

/// Turns auto preamp on, or off at the level it had.
pub fn set_auto_preamp(eq: &mut Eq, on: bool, sample_rate: f64) {
    eq.preamp = if on {
        Preamp::Auto
    } else {
        Preamp::Manual(eq.preamp_db(sample_rate).unwrap_or(0.0))
    };
}

/// Suggests an IEM and a profile name for an imported file.
pub fn names_for_import(file_stem: Option<&str>, current_iem: &str) -> (String, String) {
    let Some(stem) = file_stem else {
        return (current_iem.to_owned(), "Imported".to_owned());
    };
    // AutoEq calls its files "<IEM> ParametricEQ.txt".
    match stem.strip_suffix(" ParametricEQ") {
        Some(iem) => (iem.to_owned(), "AutoEq".to_owned()),
        None => (current_iem.to_owned(), stem.to_owned()),
    }
}

pub fn is_empty(import: &Import) -> bool {
    import.bands.is_empty() && import.preamp_db.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live;
    use crate::testing::{TempDir, bands, device, model_in, preset, store_in};
    use std::fs;

    #[test]
    fn profiles_for_two_iems_survive_a_restart() {
        let dir = TempDir::new();
        let (ke4, waner) = (preset("kiwi-ears-ke4"), preset("tangzu-waner-2"));
        {
            let mut model = model_in(&dir);
            model
                .create("Kiwi Ears KE4", "AutoEq", ke4.clone())
                .unwrap();
            model
                .create("TANGZU Wan'er S.G II", "AutoEq", waner.clone())
                .unwrap();
            model
                .create("TANGZU Wan'er S.G II", "My tweak", waner.clone())
                .unwrap();
            let mut edited = waner.clone();
            edited.bands[0].gain_db = 3.3;
            model.set_current(edited);
            model.save().unwrap();
            model
                .create("TANCHJIM Bunny G", "Mine", Eq::default())
                .unwrap();
            let id = model
                .profiles
                .iter()
                .find(|p| p.name == "My tweak")
                .unwrap()
                .id
                .clone();
            model.select_profile(Some(&id)).unwrap();
            model.sync().unwrap();
        }
        let model = model_in(&dir);
        let names: Vec<_> = model
            .profiles
            .iter()
            .map(|p| (p.iem.as_str(), p.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("Kiwi Ears KE4", "AutoEq"),
                ("TANCHJIM Bunny G", "Mine"),
                ("TANGZU Wan'er S.G II", "AutoEq"),
                ("TANGZU Wan'er S.G II", "My tweak"),
            ]
        );
        assert_eq!(model.profiles[0].saved, ke4);
        assert_eq!(model.profiles[1].saved, Eq::default());
        assert_eq!(model.profiles[2].saved, waner);
        assert_eq!(model.active().unwrap().name, "My tweak");
        assert_eq!(model.current().bands[0].gain_db, 3.3);
        assert!(!model.is_dirty());
    }

    #[test]
    fn drafts_survive_switching_and_restarting() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        model.create("A", "One", bands(2)).unwrap();
        let first = model.active().unwrap().id.clone();
        model.set_current(bands(5));
        model.create("B", "Two", bands(1)).unwrap();
        assert!(!model.is_dirty());
        model.select_profile(Some(&first)).unwrap();
        assert!(model.is_dirty());
        assert_eq!(model.current(), &bands(5));
        model.sync().unwrap();

        let mut model = model_in(&dir);
        assert!(model.is_dirty());
        assert_eq!(model.current(), &bands(5));
        assert_eq!(model.active().unwrap().saved, bands(2));
        // Editing back to the saved EQ is no longer a change.
        model.set_current(bands(2));
        assert!(!model.is_dirty());
    }

    #[test]
    fn one_gesture_is_one_undo_step() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        model.create("A", "One", bands(1)).unwrap();
        for n in 2..10 {
            model.set_current(bands(n));
        }
        assert!(model.settle());
        model.set_current(bands(15));
        model.undo();
        assert_eq!(model.current(), &bands(9));
        model.undo();
        assert_eq!(model.current(), &bands(1));
        assert!(!model.is_dirty());
        model.undo();
        assert_eq!(model.current(), &bands(1));
        model.redo();
        model.redo();
        assert_eq!(model.current(), &bands(15));
        model.redo();
        assert_eq!(model.current(), &bands(15));
        model.undo();
        model.set_current(bands(3));
        model.settle();
        model.redo();
        assert_eq!(model.current(), &bands(3), "a new change clears redo");
    }

    #[test]
    fn flat_and_bad_values_cannot_be_edited_in() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        model.set_current(bands(3));
        assert_eq!(model.current(), &Eq::default());
        model.create("A", "One", bands(1)).unwrap();
        let mut bad = bands(1);
        bad.bands[0].q = f64::NAN;
        model.set_current(bad);
        model.set_current(bands(21));
        assert_eq!(model.current(), &bands(1));
    }

    #[test]
    fn a_and_b_use_the_lower_preamp() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        let level = |db| Eq {
            preamp: Preamp::Manual(db),
            bands: bands(1).bands,
        };
        model.create("A", "One", level(-6.0)).unwrap();
        model.compare(Side::B);
        assert_eq!(model.side(), Side::A, "nothing to compare yet");
        model.set_current(level(-2.0));
        assert_eq!(model.outputs()[0].preamp_db, -2.0);
        model.compare(Side::B);
        assert_eq!(
            (model.side(), model.outputs()[0].preamp_db),
            (Side::B, -6.0)
        );
        assert!(!model.can_edit());
        assert_eq!(model.shown(), &level(-6.0));
        model.compare(Side::A);
        assert_eq!(
            (model.side(), model.outputs()[0].preamp_db),
            (Side::A, -6.0)
        );
        model.set_current(level(-3.0));
        assert_eq!(
            model.outputs()[0].preamp_db,
            -3.0,
            "an edit ends the comparison"
        );
    }

    #[test]
    fn each_output_remembers_its_profile() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        model.set_devices(vec![device("dac", true), device("speakers", false)]);
        assert_eq!(model.state.device.as_deref(), Some("dac"));
        model.create("A", "One", bands(2)).unwrap();
        model.select_device("speakers");
        assert!(model.active().is_none(), "a new output starts from Flat");
        model.create("B", "Two", bands(4)).unwrap();
        let played: Vec<_> = model
            .outputs()
            .iter()
            .map(|o| (o.device.clone(), o.bands.len()))
            .collect();
        assert_eq!(played, [("dac".into(), 2), ("speakers".into(), 4)]);
        model.select_device("dac");
        assert_eq!(model.active().unwrap().name, "One");
        model.state.eq_on = false;
        assert!(
            model
                .outputs()
                .iter()
                .all(|o| o.bands.is_empty() && o.preamp_db == 0.0)
        );

        // Unplugged: still selected and editable.
        model.set_devices(vec![device("speakers", true)]);
        assert_eq!(model.state.device.as_deref(), Some("dac"));
        assert!(!model.device_connected() && model.can_edit());
    }

    #[test]
    fn deleting_can_be_undone() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        model.create("A", "One", bands(2)).unwrap();
        model.set_current(bands(3));
        let before = model.active().unwrap().clone();
        let deleted = model.delete(&before.id).unwrap().unwrap();
        assert!(model.active().is_none() && model.outputs()[0].bands.is_empty());
        assert_eq!(
            fs::read_dir(model.store().profiles_dir()).unwrap().count(),
            0
        );
        model.restore(deleted).unwrap();
        assert_eq!(model.active(), Some(&before));
    }

    #[test]
    fn a_failed_save_keeps_the_draft() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        model.create("A", "One", bands(2)).unwrap();
        model.set_current(bands(3));
        let folder = model.store().profiles_dir();
        fs::remove_dir_all(&folder).unwrap();
        fs::write(&folder, "in the way").unwrap();
        assert!(model.save().is_err());
        assert!(model.is_dirty());
        assert_eq!(model.current(), &bands(3));
    }

    #[test]
    fn same_names_never_collide_and_bad_files_are_left_alone() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        for _ in 0..3 {
            model.create("Con", "", bands(1)).unwrap();
        }
        model.create("水月雨", "竹", bands(1)).unwrap();
        model.create("../..", "\\x:y", bands(1)).unwrap();
        let folder = model.store().profiles_dir();
        fs::write(folder.join("junk.toml"), "\0\0 = [").unwrap();
        fs::write(folder.join("huge.toml"), " ".repeat(100_000)).unwrap();
        fs::write(
            folder.join("range.toml"),
            "version=1\nid='x'\nname='x'\niem='x'\n[eq]\nauto_preamp=true\n[[eq.bands]]\non=true\ntype='peak'\nfreq_hz=nan\ngain_db=1.0\nq=1.0\n",
        )
        .unwrap();
        let (model, mut unreadable) = Model::load(store_in(&dir));
        unreadable.sort();
        assert_eq!(model.profiles.len(), 5);
        assert_eq!(unreadable, ["huge.toml", "junk.toml", "range.toml"]);
        assert!(folder.join("junk.toml").exists());
    }

    #[test]
    fn two_processes_see_each_others_changes() {
        let dir = TempDir::new();
        let live = dir.path().join("live/active.toml");
        let mut window = model_in(&dir);
        window.create("A", "One", bands(1)).unwrap();
        window.create("B", "Two", bands(2)).unwrap();
        window.sync().unwrap();
        assert!(!window.needs_sync());
        let one = window.profiles[0].id.clone();

        // The tray switches while the window has an edit it has not saved.
        window.set_current(bands(5));
        let (mut tray, _) = Model::load(store_in(&dir));
        tray.select_profile(Some(&one)).unwrap();
        tray.sync().unwrap();
        assert_eq!(live::read(&live)[0].bands, bands(1).bands);
        assert!(window.sync().unwrap(), "the window notices");
        assert_eq!(window.active().unwrap().name, "One");
        assert_eq!(live::read(&live)[0].bands, bands(1).bands);
        assert!(!window.sync().unwrap());
        let two = &window.profiles[1];
        assert_eq!(two.draft.as_ref(), Some(&bands(5)), "the edit is kept");
        let (tray, _) = Model::load(store_in(&dir));
        assert_eq!(tray.profiles[1].draft.as_ref(), Some(&bands(5)));

        // And the reverse, with each side changing something else.
        let (mut tray, _) = Model::load(store_in(&dir));
        tray.state.eq_on = false;
        tray.sync().unwrap();
        let id = two.id.clone();
        window.select_profile(Some(&id)).unwrap();
        assert!(!window.sync().unwrap());
        assert!(!window.state.eq_on);
        let (tray, _) = Model::load(store_in(&dir));
        assert_eq!(tray.active().unwrap().name, "Two");
        assert!(live::read(&live)[0].bands.is_empty());
    }

    #[test]
    fn a_preview_leaves_no_trace() {
        let dir = TempDir::new();
        let live = dir.path().join("live/active.toml");
        let mut model = model_in(&dir);
        model.create("A", "One", bands(1)).unwrap();
        model.set_current(bands(4));
        model.settle();
        model.save_active().unwrap();
        model.sync().unwrap();
        let before = (model.profiles.clone(), model.state.clone());
        let file = fs::read(&live).unwrap();

        for n in [7, 9] {
            model.set_preview(Some(bands(n)));
            model.sync().unwrap();
            assert_eq!(live::read(&live)[0].bands, bands(n).bands);
            assert_eq!(model.shown(), &bands(n));
        }
        model.set_current(bands(2));
        model.undo();
        model.compare(Side::B);
        assert_eq!(model.shown(), &bands(9), "nothing else changes meanwhile");

        // A crash here: the next start plays the real profile again.
        let mut restarted = model_in(&dir);
        restarted.sync().unwrap();
        assert_eq!(fs::read(&live).unwrap(), file);

        model.set_preview(None);
        model.sync().unwrap();
        assert_eq!((model.profiles.clone(), model.state.clone()), before);
        assert_eq!(model.current(), &bands(4));
        assert_eq!(fs::read(&live).unwrap(), file);
        model.undo();
        assert_eq!(model.current(), &bands(1), "undo still works after it");
    }

    #[test]
    fn a_profile_can_go_back_to_its_source() {
        let dir = TempDir::new();
        let mut model = model_in(&dir);
        let source = Source {
            measurer: "crinacle".into(),
            rig: Some("711".into()),
            path: "crinacle/711 in-ear/KE4".into(),
            added: "2026-12-28".into(),
            original: bands(3),
        };
        model
            .create_from("KE4", "AutoEq", bands(3), Some(source.clone()))
            .unwrap();
        model.set_current(bands(5));
        model.save().unwrap();
        let mut model = {
            model.sync().unwrap();
            model_in(&dir)
        };
        assert_eq!(model.active().unwrap().source.as_ref(), Some(&source));
        let id = model.active().unwrap().id.clone();
        model.reset_to_source(&id).unwrap();
        assert_eq!(model.current(), &bands(3));
        assert_eq!(model.active().unwrap().saved, bands(5), "not saved yet");
        model.undo();
        assert_eq!(model.current(), &bands(5));
    }

    #[test]
    fn import_names_come_from_autoeq_files() {
        let names = |stem, iem| names_for_import(stem, iem);
        assert_eq!(
            names(Some("Kiwi Ears KE4 ParametricEQ"), "X"),
            ("Kiwi Ears KE4".into(), "AutoEq".into())
        );
        assert_eq!(names(Some("bassy"), "X"), ("X".into(), "bassy".into()));
        assert_eq!(names(None, "X"), ("X".into(), "Imported".into()));
    }
}
