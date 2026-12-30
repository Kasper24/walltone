//! How each wallpaper was set up, and what only that one lets people change.

use super::details::color_field;
use super::slider::Slider;
use super::style::{self, choice, palette, row};
use super::{icons, App, Selection};
use crate::api;
use crate::apply::Look;
use crate::events::Event;
use crate::library::Wallpaper;
use crate::options::{self, Changes, Choice, Control};
use crate::theme::color::Color;
use egui::{RichText, Ui};
use serde_json::{from_value, to_value};
use std::path::PathBuf;

/// The controls show the look of one wallpaper after the other.
#[derive(Default)]
pub struct Looks {
    /// For wallpapers that nothing was changed about.
    usual: Look,
    /// Whose look it is now, if it is for one in particular.
    of: Option<String>,
    /// What it was before anybody could have changed it.
    before: Look,
}

/// What a scene lets people change, once that was read from its folder.
#[derive(Default)]
pub struct Options {
    folder: Option<PathBuf>,
    choices: Vec<Choice>,
    loading: bool,
}

/// Pictures from the internet are only remembered once they are files.
fn key(selection: &Selection) -> Option<String> {
    match selection {
        Selection::Local(wallpaper) => Some(wallpaper.key()),
        Selection::Online(item) if item.kind == api::Kind::Workshop => Some(item.id.clone()),
        Selection::Online(_) => None,
    }
}

/// Without the parts that are the same for all wallpapers.
fn own(look: &Look) -> Look {
    let shared = Look::default();
    Look { outputs: shared.outputs, transition: shared.transition, ..look.clone() }
}

/// Changes in `usual` what is different between the other two.
fn follow(usual: &Look, before: &Look, now: &Look) -> Option<Look> {
    let mut target = to_value(usual).ok()?;
    let (before, now) = (to_value(before).ok()?, to_value(now).ok()?);
    crate::settings::carry_over(&mut target, &before, &now);
    // Another wallpaper has other options.
    Some(Look { own: Changes::new(), ..from_value(target).ok()? })
}

impl App {
    /// Brings back the look of the wallpaper that is open, if it is not here yet.
    pub fn recall_look(&mut self) {
        let of = self.selection.as_ref().and_then(key);
        if of == self.looks.of {
            return;
        }
        self.remember_look();
        let look = self.look_by_key(of.as_deref());
        self.looks.before = own(&look);
        self.look = look;
        self.looks.of = of;
    }

    /// Keeps what was changed since the last time.
    pub fn remember_look(&mut self) {
        let look = own(&self.look);
        if look == self.looks.before {
            return;
        }
        if let Some(usual) = follow(&self.looks.usual, &self.looks.before, &look) {
            self.looks.usual = usual;
        }
        if let Some(key) = &self.looks.of {
            self.settings.desktop.looks.insert(key.clone(), look.clone());
        }
        self.looks.before = look;
    }

    /// The look to show a wallpaper with, whichever one is open now.
    pub fn look_to_show(&mut self, wallpaper: &Wallpaper) -> Look {
        self.remember_look();
        let key = wallpaper.key();
        let look = self.look_by_key(Some(&key));
        // It should be the same the next time, when others may be usual.
        if own(&look) != Look::default() {
            self.settings.desktop.looks.insert(key, own(&look));
        }
        look
    }

    fn look_by_key(&self, key: Option<&str>) -> Look {
        let look = key.and_then(|key| self.settings.desktop.looks.get(key));
        let look = look.unwrap_or(&self.looks.usual).clone();
        let Look { outputs, transition, .. } = &self.look;
        Look { outputs: outputs.clone(), transition: transition.clone(), ..look }
    }

    /// Starts reading what can be changed about a scene, unless that has been done.
    pub fn need_options(&mut self, selection: &Selection) {
        let wallpaper = match selection {
            Selection::Local(wallpaper) => Some(wallpaper),
            Selection::Online(item) => self.owned(item),
        };
        // The engine has no way to tell web pages about them.
        let wallpaper = wallpaper.filter(|wallpaper| wallpaper.is_scene());
        let folder = wallpaper.map(|wallpaper| wallpaper.path.clone());
        if folder == self.options.folder {
            return;
        }
        let loading = folder.is_some();
        self.options = Options { folder: folder.clone(), choices: Vec::new(), loading };
        if let Some(folder) = folder {
            self.jobs.run(move |_| {
                let choices = options::read(&folder);
                Event::Options(folder, choices)
            });
        }
    }

    pub fn received_options(&mut self, folder: PathBuf, choices: Vec<Choice>) {
        if self.options.folder.as_ref() == Some(&folder) {
            let labels = choices.iter().map(|choice| choice.label.as_str());
            self.fonts.check(&self.jobs.context, labels);
            self.options.choices = choices;
            self.options.loading = false;
        }
    }

    /// Whoever is looking at them should not have to come back for the next ones.
    pub fn has_options(&self, looking: bool) -> bool {
        !self.options.choices.is_empty() || self.options.loading && looking
    }

    pub fn option_controls(&mut self, ui: &mut Ui) {
        if self.options.loading {
            return;
        }
        let changes = &mut self.look.own;
        ui.weak("Made by the creator of this wallpaper. Set it to see what you changed.");
        ui.add_space(4.0);
        for choice in options::visible(&self.options.choices, changes) {
            let mut control = choice.current(changes);
            if ui.push_id(&choice.key, |ui| show(ui, &choice.label, &mut control)).inner {
                choice.change(&control, changes);
            }
        }
        ui.add_space(4.0);
        let text = "Reset these options";
        if style::button(ui, !changes.is_empty(), icons::ROTATE_CCW, text, None).clicked() {
            changes.clear();
        }
    }
}

/// Whether it was changed.
fn show(ui: &mut Ui, label: &str, control: &mut Control) -> bool {
    match control {
        Control::Heading => {
            ui.add_space(8.0);
            ui.label(style::bold(label, 15.0));
            false
        }
        Control::Note => {
            ui.add(egui::Label::new(RichText::new(label).weak()).wrap());
            false
        }
        Control::Switch(on) => style::switch(ui, on, label).changed(),
        Control::Slider { value, min, max, step, decimals } => line(ui, label, |ui| {
            let slider = Slider::new(value, *min..=*max).step_by(*step).decimals(*decimals);
            ui.add(slider).changed()
        }),
        Control::Color(color) => line(ui, label, |ui| {
            let before = color.hex();
            let mut hex = before.clone();
            color_field(ui, "color", &mut hex);
            let picked = Color::parse(&hex).filter(|_| hex != before);
            *color = picked.unwrap_or(*color);
            picked.is_some()
        }),
        Control::List { value, options } => line(ui, label, |ui| {
            let all: Vec<_> = (0..options.len()).collect();
            // Something that is not in the list is shown as it is.
            let mut index = options.iter().position(|(known, _)| known == value);
            let index = index.get_or_insert(usize::MAX);
            let name = |i: usize| options.get(i).map_or(value.clone(), |(_, name)| name.clone());
            let changed = choice(ui, "list", index, &all, name);
            if let Some((picked, _)) = options.get(*index).filter(|_| changed) {
                value.clone_from(picked);
            }
            changed
        }),
        Control::Text(text) => line(ui, label, |ui| {
            let edit = egui::TextEdit::singleline(text).margin(egui::vec2(10.0, 8.0));
            ui.add(edit.desired_width(ui.available_width())).changed()
        }),
    }
}

/// Like any other row, but names that are too long for that get a line of their own.
fn line(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui) -> bool) -> bool {
    let color = palette(ui).weak;
    let width = ui.painter().layout_no_wrap(label.into(), style::font(14.0), color).size().x;
    if width <= style::label_width(ui) {
        return row(ui, label, control);
    }
    ui.add_space(4.0);
    ui.add(egui::Label::new(RichText::new(label).font(style::font(14.0)).weak()).wrap());
    ui.horizontal(control).inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_changed_becomes_usual() {
        let mut usual = Look { speed: 2.0, ..Look::default() };
        usual.engine.volume = 80;
        let mut before = Look::default();
        before.engine.volume = 10;
        let mut now = before.clone();
        now.engine.fps = 60;
        now.own.insert("rain".into(), "false".into());
        let usual = follow(&usual, &before, &now).unwrap();
        assert_eq!((usual.engine.volume, usual.engine.fps, usual.speed), (80, 60, 2.0));
        assert!(usual.own.is_empty());
    }
}
