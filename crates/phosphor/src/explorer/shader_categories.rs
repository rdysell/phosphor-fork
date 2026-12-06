use std::collections::{BTreeMap, BTreeSet};

use eframe::egui;
use phosphor_engine::shaders::{self, ShaderDesc};

pub(crate) const STORAGE_KEY: &str = "shader_categories";

#[derive(Default)]
pub(crate) struct ShaderCategories {
    assignments: BTreeMap<String, String>,
    editor: Option<CategoryEditor>,
}

#[derive(Default)]
struct CategoryEditor {
    search: String,
    selected: Option<&'static str>,
    category: String,
    error: Option<String>,
}

impl ShaderCategories {
    pub(crate) fn load(stored: Option<String>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let stored = storage_path()
            .and_then(|path| match std::fs::read_to_string(path) {
                Ok(json) => Some(json),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    log::warn!("Couldn't read shader categories: {error}");
                    None
                }
            })
            .or(stored);
        let assignments = stored
            .and_then(
                |json| match serde_json::from_str::<BTreeMap<String, String>>(&json) {
                    Ok(mut assignments) => {
                        assignments.retain(|id, category| {
                            *category = category.trim().to_owned();
                            editable(id) && valid_category(category)
                        });
                        Some(assignments)
                    }
                    Err(error) => {
                        log::warn!("Couldn't read shader categories: {error}");
                        None
                    }
                },
            )
            .unwrap_or_default();
        Self {
            assignments,
            editor: None,
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn to_json(&self) -> String {
        serde_json::to_string(&self.assignments).expect("a map of strings serializes to JSON")
    }

    pub(crate) fn category(&self, id: &str) -> &str {
        self.assignments
            .get(id)
            .map(String::as_str)
            .unwrap_or_else(|| default_category(id))
    }

    pub(super) fn available(&self, shaders: &[&ShaderDesc]) -> Vec<String> {
        let mut categories: BTreeSet<&str> = shaders
            .iter()
            .map(|shader| self.category(shader.id))
            .collect();
        let mut ordered: Vec<String> = super::CATEGORY_ORDER
            .iter()
            .filter(|category| categories.remove(**category))
            .map(|category| (*category).to_string())
            .collect();
        ordered.extend(categories.into_iter().map(str::to_string));
        ordered
    }

    pub(crate) fn for_each_grouped(
        &self,
        ui: &mut egui::Ui,
        shaders: &[&ShaderDesc],
        mut item: impl FnMut(&mut egui::Ui, &ShaderDesc),
    ) {
        let groups = self.available(shaders);
        for category in &groups {
            if groups.len() > 1 {
                crate::ui::hint(ui, category);
            }
            for shader in shaders
                .iter()
                .filter(|shader| self.category(shader.id) == category)
            {
                item(ui, shader);
            }
        }
    }

    pub(super) fn open(&mut self, selected: Option<&'static str>) {
        let editor = self.editor.get_or_insert_with(Default::default);
        if let Some(id) = selected {
            editor.search.clear();
            editor.select(id, self.assignments.get(id).map(String::as_str));
        }
    }

    fn save_category(&mut self, id: &str, category: &str) -> Result<(), String> {
        let category = category.trim();
        if !category.is_empty() && !valid_category(category) {
            return Err(
                "Use a category name other than All categories, Favorites, Hidden, or Recent."
                    .into(),
            );
        }
        let category = super::CATEGORY_ORDER
            .iter()
            .copied()
            .chain(self.assignments.values().map(String::as_str))
            .find(|existing| existing.to_lowercase() == category.to_lowercase())
            .unwrap_or(category);
        let mut assignments = self.assignments.clone();
        if category.is_empty() || category == default_category(id) {
            assignments.remove(id);
        } else {
            assignments.insert(id.into(), category.into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = storage_path().ok_or("No settings folder is available.")?;
            let json =
                serde_json::to_vec_pretty(&assignments).map_err(|error| error.to_string())?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            crate::project_files::write_whole(&path, json).map_err(|error| error.to_string())?;
        }
        self.assignments = assignments;
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn storage_path() -> Option<std::path::PathBuf> {
    Some(crate::show::storage_dir()?.join("shader-categories.json"))
}

fn valid_category(category: &str) -> bool {
    !category.trim().is_empty()
        && !category.chars().any(char::is_control)
        && ![
            "all",
            "all categories",
            "favorites",
            "hidden",
            "recent",
            "★",
        ]
        .iter()
        .any(|reserved| category.trim().eq_ignore_ascii_case(reserved))
}

fn default_category(id: &str) -> &'static str {
    if id.starts_with(shaders::ISF_TRANSITION) {
        "Transitions"
    } else if id.starts_with(shaders::CUSTOM_BLEND) {
        "Yours"
    } else {
        shaders::info(id).0
    }
}

pub(super) fn editable(id: &str) -> bool {
    [
        shaders::ISF_EFFECT,
        shaders::ISF_GENERATOR,
        shaders::ISF_TRANSITION,
        shaders::CUSTOM_EFFECT,
        shaders::CUSTOM_GENERATOR,
        shaders::CUSTOM_BLEND,
    ]
    .iter()
    .any(|prefix| id.starts_with(prefix))
}

fn kind(id: &str) -> &'static str {
    if id.starts_with(shaders::ISF_TRANSITION) {
        "ISF transition"
    } else if id.starts_with(shaders::CUSTOM_BLEND) {
        "WGSL blend"
    } else if id.starts_with(shaders::ISF_GENERATOR) {
        "ISF source"
    } else if id.starts_with(shaders::CUSTOM_GENERATOR) {
        "WGSL source"
    } else if id.starts_with(shaders::ISF_EFFECT) {
        "ISF effect"
    } else {
        "WGSL effect"
    }
}

impl CategoryEditor {
    fn select(&mut self, id: &'static str, assignment: Option<&str>) {
        self.selected = Some(id);
        self.category = assignment.unwrap_or_default().into();
        self.error = None;
    }
}

pub(crate) fn window(ctx: &egui::Context, categories: &mut ShaderCategories) {
    let Some(mut editor) = categories.editor.take() else {
        return;
    };
    let mut list: Vec<_> = shaders::all_generators()
        .into_iter()
        .chain(shaders::all_effects())
        .chain(shaders::all_transitions())
        .chain(shaders::all_mixers())
        .filter(|shader| editable(shader.id))
        .collect();
    list.sort_by_key(|shader| (shader.name.to_lowercase(), shader.id));
    let mut open = true;
    crate::ui::dialog(ctx, "Shader categories")
        .open(&mut open)
        .default_width(430.0)
        .show(ctx, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut editor.search)
                    .hint_text("Search name, category, or shader type")
                    .desired_width(f32::INFINITY),
            );
            let query = editor.search.to_lowercase();
            let mut found = false;
            crate::ui::column_scroll(ui)
                .max_height(240.0)
                .show(ui, |ui| {
                    for shader in &list {
                        let category = categories.category(shader.id);
                        let text = format!("{} · {} · {category}", shader.name, kind(shader.id));
                        let haystack = text.to_lowercase();
                        if query.split_whitespace().all(|word| haystack.contains(word)) {
                            found = true;
                            if crate::ui::pick_item(ui, editor.selected == Some(shader.id), text)
                                .clicked()
                            {
                                editor.select(
                                    shader.id,
                                    categories.assignments.get(shader.id).map(String::as_str),
                                );
                            }
                        }
                    }
                    if !found {
                        crate::ui::empty_note(ui, "No shaders match.");
                    }
                });
            if let Some(shader) = list
                .iter()
                .find(|shader| Some(shader.id) == editor.selected)
            {
                ui.separator();
                crate::ui::heading(ui, shader.name);
                ui.horizontal_wrapped(|ui| {
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut editor.category)
                            .hint_text(default_category(shader.id))
                            .desired_width(160.0),
                    );
                    let mut existing = categories.available(&list);
                    crate::ui::dropdown(ui, "existing_shader_categories", 120.0)
                        .selected_text("Use existing")
                        .show_ui(ui, |ui| {
                            existing.retain(|category| valid_category(category));
                            for category in existing {
                                crate::ui::pick_value(
                                    ui,
                                    &mut editor.category,
                                    category.clone(),
                                    category,
                                );
                            }
                        });
                    let save = crate::ui::command(ui, "Save category").clicked()
                        || (input.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                    let reset = crate::ui::command_if(
                        ui,
                        categories.assignments.contains_key(shader.id),
                        "Use default",
                    )
                    .clicked();
                    if save || reset {
                        let category = if reset { "" } else { &editor.category };
                        match categories.save_category(shader.id, category) {
                            Ok(()) => editor.select(
                                shader.id,
                                categories.assignments.get(shader.id).map(String::as_str),
                            ),
                            Err(error) => editor.error = Some(error),
                        }
                    }
                });
                if let Some(error) = &editor.error {
                    ui.colored_label(crate::theme::WARN, error);
                }
            }
        });
    if open {
        categories.editor = Some(editor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_categories_replace_defaults_and_appear_in_filters() {
        let isf =
            shaders::intern_desc("isf:category_test", "ISF example", "isf_category_test", &[]);
        let wgsl = shaders::intern_desc(
            "custom:category_test",
            "WGSL example",
            "custom_category_test",
            &[],
        );
        let listed = [isf, wgsl, shaders::effect("blur").unwrap()];
        let mut categories = ShaderCategories::default();
        assert_eq!(categories.available(&listed), ["Blur", "Yours", "ISF"]);
        categories.assignments.extend([
            (isf.id.into(), "Audio Reactive".into()),
            (wgsl.id.into(), "Audio Reactive".into()),
        ]);
        assert_eq!(categories.available(&listed), ["Blur", "Audio Reactive"]);
        assert!(!valid_category(" Favorites "));
        assert!(!valid_category("hidden"));
    }
}
