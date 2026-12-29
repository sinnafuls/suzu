//! New profile, rename and import.

use eframe::egui::{
    Align, Color32, Context, Frame, Id, Key, Layout, Margin, Modal, RichText, ScrollArea, Ui,
};
use suzu_core::Eq;

use crate::app::App;
use crate::model::{is_empty, names_for_import};
use crate::setup::Job;
use crate::store::Profile;
use crate::theme::*;
use crate::widgets::{Kind, button, labelled_field};

/// The two names every profile has.
#[derive(Default)]
pub struct Names {
    pub iem: String,
    pub name: String,
    iem_first: bool,
    shown: bool,
}

pub struct Import {
    pub names: Names,
    pub import: suzu_core::Import,
}

pub enum Dialog {
    New(Names),
    Edit(String, Names),
    Import(Import),
    /// Its state is in `App::finder`, as downloads end in there.
    Find,
    Setup(Job),
    SetupFailed(Job, String),
}

impl Import {
    pub fn new(import: suzu_core::Import, stem: Option<&str>, current_iem: &str) -> Self {
        let (iem, name) = names_for_import(stem, current_iem);
        let iem_first = iem.is_empty();
        Self {
            names: Names {
                iem,
                name,
                iem_first,
                shown: false,
            },
            import,
        }
    }
}

impl Dialog {
    pub fn new_profile(iem: &str) -> Self {
        Self::New(Names {
            iem: iem.to_owned(),
            name: "My tweak".to_owned(),
            iem_first: iem.is_empty(),
            shown: false,
        })
    }

    pub fn edit(profile: &Profile, iem_first: bool) -> Self {
        Self::Edit(
            profile.id.clone(),
            Names {
                iem: profile.iem.clone(),
                name: profile.name.clone(),
                iem_first,
                shown: false,
            },
        )
    }
}

enum Answer {
    Open,
    Cancel,
    Accept,
}

impl App {
    pub fn dialogs(&mut self, ctx: &Context) {
        if let Some(Dialog::Find) = self.dialog {
            return self.finder_dialog(ctx);
        }
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let frame = Frame::new()
            .fill(SURFACE)
            .stroke(line(BORDER))
            .corner_radius(DIALOG_RADIUS)
            .inner_margin(Margin::same(20));
        let modal = Modal::new(Id::unique("dialog"))
            .backdrop_color(Color32::from_black_alpha(153))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.spacing_mut().item_spacing.y = 10.0;
                let iems = self.model.iems();
                let output = self.model.device_name();
                match &mut dialog {
                    Dialog::New(names) => names_dialog(ui, "New profile", "Create", names, &iems),
                    Dialog::Edit(_, names) => {
                        names_dialog(ui, "Edit profile", "Save", names, &iems)
                    }
                    Dialog::Import(import) => import_dialog(ui, import, &iems),
                    Dialog::Setup(job) => setup_dialog(ui, *job, output),
                    Dialog::SetupFailed(job, why) => setup_failed(ui, *job, why),
                    Dialog::Find => Answer::Cancel,
                }
            });
        let answer = if modal.should_close() {
            Answer::Cancel
        } else {
            modal.inner
        };
        match answer {
            Answer::Open => self.dialog = Some(dialog),
            Answer::Cancel => {}
            Answer::Accept => self.accept(ctx, dialog),
        }
    }

    fn accept(&mut self, ctx: &Context, dialog: Dialog) {
        match dialog {
            Dialog::New(names) => {
                self.selected = None;
                self.page = crate::app::Page::Eq;
                let result = self.model.create(&names.iem, &names.name, Eq::default());
                self.check("Couldn't create the profile", result);
            }
            Dialog::Edit(id, names) => {
                let result = self.model.rename(&id, &names.iem, &names.name);
                self.check("Couldn't save the profile", result);
            }
            Dialog::Setup(job) | Dialog::SetupFailed(job, _) => self.set_up(ctx, job),
            Dialog::Find => {}
            Dialog::Import(Import { names, import }) => {
                self.selected = None;
                self.page = crate::app::Page::Eq;
                let result = self.model.create(&names.iem, &names.name, import.into_eq());
                self.check("Couldn't create the profile", result);
            }
        }
    }
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(dialog_title()));
}

fn note(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).color(color));
}

fn code(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(BG)
        .stroke(line(BORDER))
        .corner_radius(RADIUS)
        .inner_margin(Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt(text)
                .max_height(96.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(text).font(small()));
                });
        });
}

fn names_dialog(
    ui: &mut Ui,
    heading: &str,
    accept: &str,
    names: &mut Names,
    iems: &[String],
) -> Answer {
    title(ui, heading);
    name_fields(ui, names, iems);
    let ready = !names.name.trim().is_empty();
    buttons(ui, Kind::Primary, accept, ready)
}

fn setup_dialog(ui: &mut Ui, job: Job, output: &str) -> Answer {
    let (heading, words): (String, &[&str]) = match job {
        Job::Install => (
            format!("Install on {output}?"),
            &[
                "Windows only loads signed audio effects, and Suzu isn't signed. So this turns \
                 that protection off for the whole PC. Some apps may then refuse to play \
                 protected music or video. Uninstalling turns it back on.",
                "Suzu backs up the settings it changes. All sound stops for a few seconds.",
            ],
        ),
        Job::Repair => (
            format!("Repair on {output}?"),
            &[
                "This puts back what Windows or a driver has changed, so that the EQ is heard \
                 again. That includes audio enhancements for this output, and turning off the \
                 protection against unsigned effects for the whole PC.",
                "All sound stops for a few seconds.",
            ],
        ),
        Job::Uninstall => (
            "Uninstall the audio engine?".into(),
            &[
                "It is taken out of every output, and Windows' audio settings go back to what \
                 they were. Your profiles stay, but no EQ is heard. That can be louder.",
                "All sound stops for a few seconds.",
            ],
        ),
    };
    title(ui, &heading);
    for words in words {
        note(ui, words, TEXT2);
    }
    let kind = if job == Job::Uninstall {
        Kind::Danger
    } else {
        Kind::Primary
    };
    buttons(ui, kind, job.name(), true)
}

fn setup_failed(ui: &mut Ui, job: Job, why: &str) -> Answer {
    title(ui, &format!("{} didn't work", job.name()));
    code(ui, why);
    buttons(ui, Kind::Primary, "Try again", true)
}

fn name_fields(ui: &mut Ui, names: &mut Names, iems: &[String]) {
    let iem_id = Id::unique("profile iem");
    let name_id = Id::unique("profile name");
    // A dialog's first pass only measures it, and would drop the focus again.
    if !names.shown && !ui.is_sizing_pass() {
        names.shown = true;
        let first = if names.iem_first { iem_id } else { name_id };
        ui.memory_mut(|memory| memory.request_focus(first));
    }
    labelled_field(ui, iem_id, "IEM", &mut names.iem);
    let others: Vec<_> = iems
        .iter()
        .filter(|iem| **iem != names.iem)
        .take(6)
        .collect();
    if !others.is_empty() {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = eframe::egui::vec2(4.0, 4.0);
            ui.horizontal_wrapped(|ui| {
                for iem in others {
                    if button(ui, Kind::Secondary, iem).clicked() {
                        names.iem.clone_from(iem);
                    }
                }
            });
        });
    }
    labelled_field(ui, name_id, "Profile name", &mut names.name);
}

fn import_dialog(ui: &mut Ui, import: &mut Import, iems: &[String]) -> Answer {
    title(ui, "Import");
    let found = &import.import;
    let empty = is_empty(found);
    if empty {
        note(ui, "No EQ was found in this text.", ERR);
    } else {
        let bands = match found.bands.len() {
            1 => "1 band".to_owned(),
            n => format!("{n} bands"),
        };
        let preamp = match found.preamp_db {
            Some(db) => format!("preamp {}", crate::number::Number::Preamp.format(db)),
            None => "no preamp in the file, so auto preamp is on".to_owned(),
        };
        note(ui, &format!("{bands}, {preamp}"), TEXT2);
    }
    if !found.skipped.is_empty() {
        let lines = found.skipped.len();
        let heading = if lines == 1 {
            "1 line was skipped:".to_owned()
        } else {
            format!("{lines} lines were skipped:")
        };
        note(ui, &heading, WARN);
        let list: Vec<String> = found
            .skipped
            .iter()
            .take(200)
            .map(|s| {
                let text: String = s.text.chars().take(60).collect();
                format!("Line {}: {}\n    {text}", s.line, s.reason)
            })
            .collect();
        code(ui, &list.join("\n"));
    }
    if !empty {
        name_fields(ui, &mut import.names, iems);
    }
    buttons(
        ui,
        Kind::Primary,
        "Create profile",
        !empty && !import.names.name.trim().is_empty(),
    )
}

/// Cancel and accept. Enter accepts, unless a button has the focus.
fn buttons(ui: &mut Ui, kind: Kind, accept: &str, allowed: bool) -> Answer {
    let mut answer = Answer::Open;
    let mut on_button = false;
    ui.allocate_ui_with_layout(
        eframe::egui::vec2(ui.available_width(), CONTROL),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.add_enabled_ui(allowed, |ui| {
                let response = button(ui, kind, accept);
                on_button |= response.has_focus();
                if response.clicked() {
                    answer = Answer::Accept;
                }
            });
            let response = button(ui, Kind::Secondary, "Cancel");
            on_button |= response.has_focus();
            if response.clicked() {
                answer = Answer::Cancel;
            }
        },
    );
    if allowed && !on_button && ui.input(|i| i.key_pressed(Key::Enter)) {
        answer = Answer::Accept;
    }
    answer
}
