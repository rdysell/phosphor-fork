//! Private column playback. It owns its decoders and render targets and presents only to an egui window.

use super::{State, egui, egui_wgpu};
use crate::media::MediaManager;
use phosphor_engine::{Composition, Engine, shaders};

const PREVIEW_SIZE: u32 = 640;
const PREVIEW_INTERVAL: f64 = 1.0 / 30.0;
/// How often the column is looked at again for changes (a clip's settings or effects, a layer's look, the master's).
const FOLLOW_INTERVAL: f64 = 0.25;

pub(crate) struct ColumnPreview {
    pub(crate) column: usize,
    started: f64,
    playing: bool,
    next_frame: f64,
    project: Composition,
    /// What `project` was made from (`fingerprint`), and when the column was last looked at.
    made_from: u64,
    next_look: f64,
    shader_ids: Vec<String>,
    has_external_shaders: bool,
    engine: Engine,
    media: MediaManager,
    models: crate::models::Models,
    #[cfg(not(target_arch = "wasm32"))]
    milkdrop: crate::milkdrop::Visualizers,
    #[cfg(not(target_arch = "wasm32"))]
    gdrop: crate::gdrop::GDrops,
    render_state: egui_wgpu::RenderState,
    texture: Option<egui::TextureId>,
}

fn preview_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (PREVIEW_SIZE as f32 / width.max(height).max(1) as f32).min(1.0);
    (
        ((width as f32 * scale).round() as u32).max(16),
        ((height as f32 * scale).round() as u32).max(16),
    )
}

impl Drop for ColumnPreview {
    fn drop(&mut self) {
        if let Some(texture) = self.texture {
            self.render_state.renderer.write().free_texture(&texture);
        }
    }
}

/// The column as its own small project (preview-sized).
fn build(comp: &Composition, column: usize) -> Option<Composition> {
    let mut project = comp.column_preview(column)?;
    (project.width, project.height) = preview_size(project.width, project.height);
    for comp in &mut project.comps {
        if comp.width > 0 && comp.height > 0 {
            (comp.width, comp.height) = preview_size(comp.width, comp.height);
        }
    }
    Some(project)
}

/// Everything the preview shows, as one number: a change to a clip, an effect, a layer's look changes it.
fn fingerprint(project: &Composition) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(project).unwrap_or_default().hash(&mut h);
    h.finish()
}

impl ColumnPreview {
    fn start(st: &State, column: usize, now: f64) -> Option<Self> {
        let render_state = st.render_state.clone()?;
        let project = build(&st.comp, column)?;
        let made_from = fingerprint(&project);
        let shader_ids = project.used_shader_ids();
        let has_external_shaders = shader_ids
            .iter()
            .filter_map(|id| shaders::custom_desc(id))
            .any(|d| shaders::is_external(d.entry));
        let core = st.core.lock();
        let engine = core.engine.as_ref()?.preview_renderer();
        let media = core.media.preview();
        Some(Self {
            column,
            started: now,
            playing: false,
            next_frame: now,
            project,
            made_from,
            next_look: now + FOLLOW_INTERVAL,
            shader_ids,
            has_external_shaders,
            engine,
            media,
            models: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            milkdrop: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            gdrop: Default::default(),
            render_state,
            texture: None,
        })
    }

    fn render(&mut self, st: &State, now: f64) {
        if now < self.next_frame {
            return;
        }
        self.next_frame = now + PREVIEW_INTERVAL;
        // Changed since it opened (an effect added, a clip's opacity, blend or settings): shown as it is now, the
        // movies going on where they were (same layers: the decoders stay).
        if now >= self.next_look {
            self.next_look = now + FOLLOW_INTERVAL;
            if let Some(project) = build(&st.comp, self.column) {
                let f = fingerprint(&project);
                if f != self.made_from {
                    self.made_from = f;
                    self.shader_ids = project.used_shader_ids();
                    self.has_external_shaders = self.shader_ids.iter().filter_map(|id| shaders::custom_desc(id)).any(|d| shaders::is_external(d.entry));
                    self.project = project;
                }
            }
        }
        if let Some(live) = st.core.lock().engine.as_mut() {
            live.sync_preview_shaders(&mut self.engine, &self.shader_ids);
        }
        let elapsed = if self.playing {
            (now - self.started).max(0.0)
        } else {
            0.0
        };
        self.media.sync(&self.project, &mut self.engine);
        self.media
            .update_video(&self.project, &mut self.engine, elapsed);
        // Give the movies a common start. A slow or unreachable file doesn't hold up the others indefinitely.
        if !self.playing && (self.media.caught_up(&self.project) || now - self.started >= 2.0) {
            self.started = now;
            self.playing = true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.milkdrop.update(
            &self.project,
            &mut self.engine,
            &st.audio,
            elapsed,
            &mut self.media.errors,
        );
        #[cfg(not(target_arch = "wasm32"))]
        self.gdrop
            .update(&self.project, &mut self.engine, &st.audio);
        self.media
            .errors
            .extend(self.models.update(&self.project, &mut self.engine));
        let mods = phosphor_engine::ModInputs {
            time: elapsed as f32,
            ..st.mod_inputs
        };
        self.engine.render(&self.project, elapsed as f32, &mods);
        if self.texture.is_none()
            && let Some(picture) = self.engine.output()
        {
            let id = self.render_state.renderer.write().register_native_texture(
                &self.render_state.device,
                &picture.view,
                phosphor_engine::wgpu::FilterMode::Linear,
            );
            self.texture = Some(id);
        }
    }
}

impl State {
    pub(crate) fn toggle_column_preview(&mut self, column: usize, now: f64) {
        if self
            .column_preview
            .as_ref()
            .is_some_and(|preview| preview.column == column)
        {
            self.column_preview = None;
        } else if let Some(preview) = ColumnPreview::start(self, column, now) {
            self.column_preview = Some(preview);
            // (Shown in its panel: where you docked it last, else beside the others.)
            self.open_tab = Some(crate::panels::Tab::ColumnPreview);
        }
    }
}

/// The Column Preview panel: the column being previewed, playing (it renders only while this panel is on screen).
pub(crate) fn column_preview_panel(ui: &mut egui::Ui, st: &mut State) {
    let Some(mut preview) = st.column_preview.take() else {
        crate::ui::help(ui, "Nothing previewed. In the clip grid, use a column header's preview button: the column plays here privately (not on the outputs), and changes to its clips show as you make them.");
        return;
    };
    let now = ui.input(|i| i.time);
    preview.render(st, now);
    let mut stop = false;
    crate::ui::toolbar(ui, |ui| {
        crate::ui::heading(ui, format!("Column {}", preview.column + 1));
        stop = crate::ui::command(ui, "Stop preview").clicked();
    });
    if preview.has_external_shaders {
        crate::ui::hint(ui, "FFGL plug-ins are skipped in column preview.");
    }
    for error in preview.media.errors.values().take(3) {
        crate::ui::hint(ui, error);
    }
    let aspect = preview.project.width as f32 / preview.project.height as f32;
    let size = ui.available_size().max(egui::vec2(160.0, 90.0));
    let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(area, 0.0, crate::theme::PICTURE_BG);
    if let Some(texture) = preview.texture {
        crate::ui::paint_texture(ui.painter(), texture, crate::ui::fit_rect(area, aspect));
    }
    if !stop {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(PREVIEW_INTERVAL));
        st.column_preview = Some(preview);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn column_preview_plays_a_movie_without_opening_its_audio() {
    use phosphor_engine::{ModInputs, SourceSpec, wgpu};
    let Some(path) = std::env::var_os("PHOSPHOR_PREVIEW_MOVIE_TEST") else {
        return;
    };
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))
            .expect("GPU for the column preview video test");
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    let live = Engine::new(device, queue);
    let mut comp = Composition {
        width: 64,
        height: 36,
        ..Default::default()
    };
    let row = comp.add_layer().id;
    comp.place_clips(
        row,
        0,
        vec![(
            "Preview movie".into(),
            SourceSpec::Movie {
                name: "Preview movie".into(),
                path: Some(path.to_string_lossy().into_owned()),
            },
        )],
    );
    let project = comp.column_preview(0).unwrap();
    let mut renderer = live.preview_renderer();
    let mut media = MediaManager::default().preview();
    let start = std::time::Instant::now();
    let mut first = None;
    loop {
        let elapsed = start.elapsed().as_secs_f64();
        media.sync(&project, &mut renderer);
        media.update_video(&project, &mut renderer, elapsed);
        assert!(media.errors.is_empty(), "{:?}", media.errors);
        assert!(!media.has_sound(row));
        if media.flow.movies > 0 {
            renderer.render(&project, elapsed as f32, &ModInputs::default());
            let (_, _, pixels) = renderer.read_output().expect("preview picture");
            if first.as_ref().is_some_and(|frame| *frame != pixels) {
                break;
            }
            first.get_or_insert(pixels);
        }
        assert!(
            elapsed < 5.0,
            "the preview did not advance to a new movie frame"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The preview follows the column: a clip's look, its effects or the layer's changing makes a new picture to show.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn a_change_in_the_column_changes_what_the_preview_shows() {
    use phosphor_engine::SourceSpec;
    let mut comp = Composition { width: 64, height: 36, ..Default::default() };
    let row = comp.add_layer().id;
    comp.place_clips(row, 0, vec![("Plasma".into(), SourceSpec::Generator("plasma".into()))]);
    let first = fingerprint(&build(&comp, 0).unwrap());
    assert_eq!(first, fingerprint(&build(&comp, 0).unwrap()), "nothing changed: the same");
    comp.layer_mut(row).unwrap().clips[0].blend = Some(phosphor_engine::BlendMode::Screen);
    let blended = fingerprint(&build(&comp, 0).unwrap());
    assert_ne!(first, blended, "the clip's blend mode");
    let fx = comp.new_effect("invert").unwrap();
    comp.layer_mut(row).unwrap().clips[0].effects.push(fx);
    assert_ne!(blended, fingerprint(&build(&comp, 0).unwrap()), "an effect added to the clip");
}
