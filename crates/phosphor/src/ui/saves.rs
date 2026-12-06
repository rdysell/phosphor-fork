//! Save the current thing under a name, and pick a saved one to load or delete (looks, venues…).

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;

use super::widgets::{hint, label};
use crate::presets::PresetStore;

/// What the user asked for this frame.
pub(crate) enum SaveAction {
    /// Load this saved JSON.
    Load(String),
    /// Something went wrong (shown by the caller).
    Error(String),
}

/// A menu button holding `named_saves` (Venues, Control Surfaces, Mappings…): returns what was picked.
pub(crate) fn saves_menu(ui: &mut egui::Ui, title: &str, about: &str, store: &mut PresetStore, name: &mut String, what: &str, current: impl FnOnce() -> String) -> Option<SaveAction> {
    let action = crate::ui::field_menu(ui, title, |ui| {
        ui.set_min_width(300.0);
        hint(ui, about);
        named_save_rows(ui, store, name, what, current)
    })
    .inner
    .flatten();
    finish_rename(ui.ctx(), store, what).or(action)
}

/// Name field + Save, then the built-in and your saved entries with Load and (yours) Save / Delete.
/// `current` makes the JSON to save; `what` names the kind in messages ("look", "venue").
pub(crate) fn named_saves(ui: &mut egui::Ui, store: &mut PresetStore, name: &mut String, what: &str, current: impl FnOnce() -> String) -> Option<SaveAction> {
    let action = named_save_rows(ui, store, name, what, current);
    finish_rename(ui.ctx(), store, what).or(action)
}

fn finish_rename(ctx: &egui::Context, store: &mut PresetStore, what: &str) -> Option<SaveAction> {
    let key = ("preset_rename", what);
    let name = crate::ui::renamed(ctx, key)?;
    let previous = ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::new(key)))?;
    store.rename(&previous, &name).err().map(SaveAction::Error)
}

fn named_save_rows(ui: &mut egui::Ui, store: &mut PresetStore, name: &mut String, what: &str, current: impl FnOnce() -> String) -> Option<SaveAction> {
    store.ensure_loaded();
    let mut action = None;
    let mut save = None;
    ui.horizontal(|ui| {
        crate::ui::text_field(ui, name, &format!("Name this {what}"), Some(180.0));
        if crate::ui::command(ui, label(icon::FLOPPY_DISK, &format!("Save {what}"))).clicked() {
            save = Some((name.clone(), true));
        }
    });
    let builtins: Vec<_> = store.builtins().collect();
    if !builtins.is_empty() {
        crate::ui::heading(ui, "Built in");
        for p in builtins {
            ui.horizontal(|ui| {
                if crate::ui::command(ui, "Load").clicked() {
                    action = Some(SaveAction::Load(p.json.clone()));
                }
                ui.label(&p.name);
            });
        }
        ui.add_space(6.0);
        crate::ui::heading(ui, "Yours");
    }
    if store.user.is_empty() {
        crate::ui::empty_note(ui, &format!("Nothing saved yet. Name the current {what} above and save it."));
    }
    let mut delete = None;
    for p in &store.user {
        ui.horizontal(|ui| {
            if crate::ui::command(ui, "Load").clicked() {
                action = Some(SaveAction::Load(p.json.clone()));
            }
            if crate::ui::command(ui, "Save").on_hover_text(format!("Save the current {what} over {}", p.name)).clicked() {
                save = Some((p.name.clone(), false));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::small_danger(ui, icon::TRASH).on_hover_text(format!("Delete this {what}")).clicked() {
                    delete = Some(p.name.clone());
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let name = egui::Label::new(&p.name).truncate().sense(egui::Sense::click());
                    let name = ui.add(name).on_hover_text(format!("{} · Double-click to rename", p.name));
                    if name.double_clicked() {
                        let key = ("preset_rename", what);
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(key), p.name.clone()));
                        crate::ui::ask_rename(ui.ctx(), key, &p.name);
                    }
                });
            });
        });
    }
    if let Some((target, new_name)) = save {
        let json = current();
        if json.is_empty() {
            action = Some(SaveAction::Error(format!("Nothing to save: select a {what} first")));
        } else if let Err(e) = store.save(&target, &json) {
            action = Some(SaveAction::Error(e));
        } else if new_name {
            name.clear();
        }
    } else if let Some(n) = delete {
        store.delete(&n);
    }
    action
}
