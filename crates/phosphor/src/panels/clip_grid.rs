//! The clip grid's parts, shared by the Clips panel and the Stack: the transport bar (tempo, launch, bank), the
//! column headers, one layer's row of clip cells, and what the cells asked for (`RowOut`), applied in one place.

use super::*;
use phosphor_engine::{Clip, CrossGroup, PreviewItem, TriggerMode};

/// Everything a row of cells needs to know this frame (built once per panel).
pub(crate) struct Grid {
    pub cols: usize,
    pub bank: usize,
    pub cell: egui::Vec2,
    pub aspect: f32,
    pub thumb_h: u32,
    /// Files being dragged in from the Finder (over the window).
    pub drag_at: Option<egui::Pos2>,
    /// Shift / Cmd held: clicks add to the clip selection.
    pub adding: bool,
    pub selected_clip: Option<(u64, usize)>,
    /// There are layers in the project (columns launch across comps).
    pub has_layers: bool,
    /// Which columns are playing (a clip of theirs is live on some layer): only their headers are lit.
    pub live: Vec<bool>,
    populated: Vec<bool>,
    preview_column: Option<usize>,
    column_sides: Vec<CrossGroup>,
    playing_voices: std::collections::HashSet<(u64, usize)>,
    /// Keys 1–9 play the lit bank's columns (`LaunchSettings::number_keys`).
    pub number_keys: bool,
}

/// Which of the first `cols` columns have a clip playing on some layer.
pub(crate) fn live_columns(comp: &phosphor_engine::Composition, cols: usize) -> Vec<bool> {
    let mut live = vec![false; cols];
    for c in comp.playing_columns() {
        if let Some(x) = live.get_mut(c) {
            *x = true;
        }
    }
    live
}

/// Temp-data keys for the first offscreen playing column and the column to scroll to.
const OFFSCREEN_LIVE: &str = "phosphor_clip_offscreen_live";
const SCROLL_TO_LIVE: &str = "phosphor_clip_scroll_live";

impl Grid {
    pub(crate) fn new(ui: &egui::Ui, st: &State) -> Self {
        let aspect = st.aspect();
        let cols = st.comp.clip_columns.max(1);
        let bank = st.clip_page;
        let cell = egui::vec2(96.0, 96.0 / aspect + 16.0);
        let selected_clip = st.selected_clip.filter(|(row, _)| st.selected == Some(*row));
        let adding = ui.input(|i| i.modifiers.shift || i.modifiers.command)
            && selected_clip.and_then(|(row, slot)| st.comp.layer(row)?.clips.get(slot)).is_some_and(|c| !c.is_empty());
        let mut populated = vec![false; cols];
        for layer in &st.comp.layers {
            for (filled, clip) in populated.iter_mut().zip(&layer.clips) {
                *filled |= !clip.is_empty();
            }
        }
        Self {
            cols,
            bank,
            cell,
            aspect,
            thumb_h: (crate::thumbs::THUMB_W as f32 / aspect).max(1.0) as u32,
            drag_at: crate::app::file_drag_point(ui.ctx()),
            adding,
            selected_clip,
            has_layers: !st.comp.layers.is_empty(),
            live: live_columns(&st.comp, cols),
            populated,
            preview_column: st.column_preview.as_ref().map(|preview| preview.column),
            column_sides: (0..cols).map(|col| st.comp.column_cross_group(col)).collect(),
            playing_voices: st.comp.playing_column_voices().collect(),
            number_keys: st.comp.launch.number_keys,
        }
    }
}

/// The parts of `State` the cells draw with (borrowed apart from `comp`, so a layer can be `&mut` meanwhile).
pub(crate) struct CellCtx<'a> {
    pub thumbs: &'a mut crate::thumbs::Thumbs,
    pub clip_cells: &'a mut Vec<(egui::Rect, u64, usize)>,
    pub preview_wants: &'a mut Vec<(String, phosphor_engine::PreviewItem, bool)>,
    pub preview_keys: &'a mut Vec<String>,
    pub preview_textures: &'a mut Vec<Option<(egui::TextureId, (u32, u32), bool)>>,
    pub also_clips: &'a mut Vec<(u64, usize)>,
    pub ctx: egui::Context,
}

/// What a row's menu asked for (beyond fill / match the beat).
pub(crate) enum RowAct {
    Map(u8, u8),
    Shift(i32),
    ExportBank,
    ImportBank,
}

/// What the cells and row menus asked for this frame; `apply_row_out` does it all once the borrows are over.
#[derive(Default)]
pub(crate) struct RowOut {
    /// The column whose Play button was clicked.
    pub column: Option<usize>,
    preview_column: Option<usize>,
    column_side: Option<(usize, CrossGroup)>,
    /// (layer idx, slot, media idx)
    pub set_cell: Option<(usize, usize, usize)>,
    /// (layer idx, slot, a live input…)
    pub set_source: Option<(usize, usize, super::SourceDrag)>,
    /// (layer id, slot): an explorer tile dropped on a cell (an effect for the clip, or a source as the clip).
    pub palette: Option<(u64, usize, crate::explorer::PaletteDrag)>,
    pub use_current: Option<(usize, usize)>,
    /// A slot clicked to show in the Inspector.
    pub picked: Option<(u64, usize)>,
    /// An empty cell clicked on a layer showing something that's in none of its cells: that goes into this cell.
    pub capture: Option<(u64, usize)>,
    pub clear: Option<(usize, usize)>,
    pub thumb_req: Option<(u64, usize)>,
    pub beat: Option<(u64, usize)>,
    pub beat_row: Option<u64>,
    pub fill_row: Option<u64>,
    pub row_midi: Option<(u64, RowAct)>,
    /// A clip's file starred / unstarred in Media.
    pub favorite: Option<(u64, usize)>,
    /// Stop this layer's clip (`MASTER_ID`: every layer's).
    pub stop: Option<u64>,
    /// Columns to delete (a header's right-click menu).
    pub delete_columns: Option<Vec<usize>>,
    /// Keys 1–9 play columns, switched on / off.
    pub number_keys: Option<bool>,
    /// A clip dragged from one cell to another: (from, to, copy).
    pub move_clip: Option<((u64, usize), (u64, usize), bool)>,
}

/// Drag payload: a clip carried from its cell in the grid.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct ClipDrag {
    pub layer: u64,
    pub slot: usize,
}

/// Tempo (tap, bpm, resync, beat dots, MIDI clock, Link, AUTO), the launch settings, the bank and columns.
pub(crate) fn transport_bar(ui: &mut egui::Ui, st: &mut State) {
    let now = ui.ctx().input(|i| i.time);
    ui.horizontal_wrapped(|ui| {
        let tap = crate::ui::command(ui, label(icon::METRONOME, "Tap")).on_hover_text("Tap along for at least 3 beats to set the tempo and turn off audio follow");
        map_menu(ui, &tap, ControlTarget::App(phosphor_engine::AppControl::TapTempo));
        if tap.clicked() {
            st.clock.tap(now);
        }
        let mut bpm = st.clock.bpm;
        let tempo = guarded!(ui, bpm, egui::DragValue::new(&mut bpm).range(40.0..=300.0).clamp_existing_to_range(false).speed(0.5).suffix(" bpm"))
            .on_hover_text("Show tempo. Changing it turns off audio follow.");
        if bpm != st.clock.bpm {
            st.clock.set_tempo(now, bpm);
        }
        map_menu(ui, &tempo, ControlTarget::App(phosphor_engine::AppControl::Tempo));
        let resync = crate::ui::command(ui, "Resync").on_hover_text("Beat 1 = now, and it stays there (AUTO keeps the tempo; turn AUTO off and on to let the music move beat 1 again)");
        map_menu(ui, &resync, ControlTarget::App(phosphor_engine::AppControl::Resync));
        if resync.clicked() {
            st.clock.resync(now);
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(l) = &mut st.link {
                l.resync();
            }
        }
        // Beat indicator: four dots, the current one lit.
        let beat = st.clock.beat_in_bar(now);
        let phase = st.clock.phase(now);
        for i in 0..4 {
            let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
            let lit = i == beat;
            let color = if lit { accent().gamma_multiply(1.0 - 0.6 * phase) } else { crate::theme::line() };
            ui.painter().circle_filled(r.center(), if lit { 5.0 } else { 4.0 }, color);
        }
        if st.control.midi_clock.active(now) {
            let bpm = st.control.midi_clock.bpm().map_or("…".to_string(), |b| format!("{b:.1}"));
            toggle(ui, &mut st.clock.follow_midi, format!("MIDI {bpm}"))
                .on_hover_text("MIDI clock is coming in: tempo follows it, and after a Start the beat does too. Click to ignore it.");
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut on = st.link.is_some();
            let text = match &st.link {
                Some(l) => format!("LINK {}", l.peers()),
                None => "LINK".into(),
            };
            let r = toggle(ui, &mut on, text).on_hover_text("Ableton Link: share tempo and beat with Live, Traktor, Resolume and other Link apps on the network (the number = apps connected)");
            map_menu(ui, &r, ControlTarget::App(phosphor_engine::AppControl::Link));
            if r.changed() {
                st.link = on.then(|| crate::link::LinkSync::new(st.clock.bpm));
            }
        }
        let mut follow_audio = st.clock.follow_audio;
        let auto = toggle(ui, &mut follow_audio, label(icon::HEARTBEAT, "AUTO")).on_hover_text("Set the tempo and phase from the selected audio input");
        if auto.changed() {
            st.clock.set_audio_follow(follow_audio);
        }
        map_menu(ui, &auto, ControlTarget::App(phosphor_engine::AppControl::FollowAudio));
        // What the detector hears, beside its switch: a light on every kick and the tempo.
        if st.audio.is_open_or_clips() && super::audio::beat_readout(ui, &st.audio.analysis(), st.mod_inputs.audio_beat, st.clock.follow_audio, 16.0).clicked() {
            st.open_tab = Some(super::Tab::Audio);
        }
        ui.separator();
        launch_controls(ui, &mut st.comp, &st.explorer.shader_categories);
        if st.comp.launch.timing != phosphor_engine::LaunchTiming::Now {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(64.0, CONTROL_H), Sense::hover());
            if !st.pending_triggers.is_empty() {
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, format!("{} queued", st.pending_triggers.len()), egui::TextStyle::Small.resolve(ui.style()), accent());
            }
        }
        ui.separator();
        ui.label(RichText::new("Bank").small());
        // At least A–D; more when the columns need them (imported projects can have hundreds).
        let banks = st.comp.clip_columns.div_ceil(CLIP_PAGE_SIZE).max(4);
        st.clip_page = st.clip_page.min(banks - 1);
        if banks <= 8 {
            for i in 0..banks {
                if crate::ui::pick_item(ui, st.clip_page == i, bank_name(i)).clicked() {
                    st.clip_page = i;
                }
            }
        } else {
            if crate::ui::small_command(ui, icon::CARET_LEFT).clicked() {
                st.clip_page = st.clip_page.saturating_sub(1);
            }
            crate::ui::dropdown(ui, "clip_bank", 60.0).selected_text(bank_name(st.clip_page)).height(400.0).show_ui(ui, |ui| {
                for i in 0..banks {
                    let first = i * CLIP_PAGE_SIZE + 1;
                    crate::ui::pick_value(ui, &mut st.clip_page, i, format!("{}  ({first}–{})", bank_name(i), first + CLIP_PAGE_SIZE - 1));
                }
            });
            if crate::ui::small_command(ui, icon::CARET_RIGHT).clicked() {
                st.clip_page = (st.clip_page + 1).min(banks - 1);
            }
            hint(ui, format!("of {banks}"));
        }
        ui.separator();
        if crate::ui::command(ui, label(icon::PLUS, "Column")).clicked() {
            st.comp.clip_columns += 1;
        }
        // Keep the headers in the same position as columns start and stop.
        let hidden = ui.ctx().data(|d| d.get_temp::<usize>(egui::Id::new(OFFSCREEN_LIVE)));
        let jump_size = egui::vec2(CONTROL_H, CONTROL_H);
        if let Some(c) = hidden {
            if command_sized(ui, icon::PLAY, jump_size).on_hover_text(format!("Jump to playing column {}", c + 1)).clicked() {
                st.clip_page = c / CLIP_PAGE_SIZE;
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(SCROLL_TO_LIVE), c));
            }
        } else {
            ui.allocate_space(jump_size);
        }
        help(ui, &format!("Click a clip to inspect it · use the column's Play button (or keys 1–{CLIP_PAGE_SIZE} for this bank) to start and stop it · drop files onto a cell to fill the row"));
    });
}

/// Temp data: the columns picked with Shift / Cmd-click on their headers (to delete several).
fn picked_columns_key() -> egui::Id {
    egui::Id::new("clip_columns_picked")
}

/// The column headers kept in sight while the rows scroll under them: drawn above the grid's scroll area (`grid_id`),
/// following its sideways scroll. Returns the sideways offset the grid should take this frame (to bring the playing
/// column into sight), if any.
pub(crate) fn sticky_headers(ui: &mut egui::Ui, grid_id: egui::Id, grid: &Grid, head_w: f32, out: &mut RowOut) -> Option<f32> {
    let state = egui::scroll_area::State::load(ui.ctx(), grid_id);
    let x = state.map_or(0.0, |s| s.offset.x);
    // "Playing: column N" asked to bring it into sight: the grid scrolls there (the headers follow it).
    // (The headers take the request off when they draw.)
    let want = ui.ctx().data(|d| d.get_temp::<usize>(egui::Id::new(SCROLL_TO_LIVE)));
    let step = grid.cell.x + ui.spacing().item_spacing.x;
    let target = want.map(|c| (head_w + ui.spacing().item_spacing.x + c as f32 * step - ui.available_width() / 2.0 + grid.cell.x / 2.0).max(0.0));
    egui::ScrollArea::horizontal()
        .id_salt(("clip_headers", grid_id))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .scroll_source(egui::scroll_area::ScrollSource::NONE)
        .horizontal_scroll_offset(target.unwrap_or(x))
        .show(ui, |ui| column_headers(ui, grid, head_w, out));
    target
}

/// The column headers: each triggers its whole column (`head_w` = the width of the layer strips before them).
pub(crate) fn column_headers(ui: &mut egui::Ui, grid: &Grid, head_w: f32, out: &mut RowOut) {
    ui.horizontal_top(|ui| {
        // Stop every layer (Resolume's clear-all): the space over the layer strips.
        let all = ControlTarget::StopLayer(phosphor_engine::MASTER_ID);
        let stop = ui.add_enabled_ui(grid.has_layers, |ui| {
            command_sized(ui, label(icon::STOP, "Stop all"), egui::vec2((head_w - ui.spacing().item_spacing.x).max(40.0), CONTROL_H))
                .on_hover_text("Stop every layer's clip (launch fade) · right-click to map it")
        }).inner;
        if stop.clicked() {
            out.stop = Some(phosphor_engine::MASTER_ID);
        }
        mapped_badge(ui, &stop, &all);
        stop.right_menu(|ui| learn_items(ui, &all));
        let scroll = ui.ctx().data_mut(|d| d.remove_temp::<usize>(egui::Id::new(SCROLL_TO_LIVE)));
        let mut hidden = None;
        for c in 0..grid.cols {
            let keyed = grid.number_keys && c / CLIP_PAGE_SIZE == grid.bank;
            let live = grid.live.get(c).copied().unwrap_or(false);
            let mut tip = if keyed {
                format!("Play or stop this column (key {}) · other playing columns stay on · Shift-click to pick several · right-click to Learn or delete", c % CLIP_PAGE_SIZE + 1)
            } else {
                "Play or stop this column · other playing columns stay on · Shift-click to pick several · right-click to Learn or delete".to_string()
            };
            if live {
                tip = format!("Playing now. {tip}");
            }
            let header_size = egui::vec2(grid.cell.x, 3.0 * CONTROL_H + 2.0 * ui.spacing().item_spacing.y);
            ui.allocate_ui_with_layout(header_size, egui::Layout::top_down(egui::Align::Min), |ui| {
                let head = ui.add_enabled_ui(grid.has_layers, |ui| {
                    // Every playing column is lit. Its button stays in place for a second press.
                    let text = format!("{} {}", icon::PLAY, c + 1);
                    let size = egui::vec2(grid.cell.x, CONTROL_H);
                    if live {
                        action_button_sized(ui, Act::Go, text, size)
                    } else {
                        command_sized(ui, text, size)
                    }.on_hover_text(tip)
                }).inner;
                if live && !ui.clip_rect().contains_rect(head.rect) {
                    hidden.get_or_insert(c);
                }
                if Some(c) == scroll {
                    head.scroll_to_me(Some(egui::Align::Center));
                }
                // Shift / Cmd-click picks columns (several, to delete them together); a plain click plays the column.
                let mut picked: Vec<usize> = ui.ctx().data(|d| d.get_temp(picked_columns_key())).unwrap_or_default();
                if head.clicked() {
                    if ui.input(|i| i.modifiers.shift || i.modifiers.command) {
                        match picked.iter().position(|x| *x == c) {
                            Some(k) => {
                                picked.remove(k);
                            }
                            None => picked.push(c),
                        }
                    } else {
                        picked.clear();
                        out.column = Some(c);
                    }
                    ui.ctx().data_mut(|d| d.insert_temp(picked_columns_key(), picked.clone()));
                }
                if picked.contains(&c) {
                    ui.painter().rect_stroke(head.rect, 4.0, egui::Stroke::new(2.0, crate::theme::accent()), egui::StrokeKind::Inside);
                }
                mapped_badge(ui, &head, &ControlTarget::TriggerColumn(c));
                head.right_menu(|ui| {
                    learn_items(ui, &ControlTarget::TriggerColumn(c));
                    ui.separator();
                    let mut keys = grid.number_keys;
                    if toggle(ui, &mut keys, format!("Keys 1–{CLIP_PAGE_SIZE} play columns")).on_hover_text("Off: the number keys are free; map any key to a column with Learn above").changed() {
                        out.number_keys = Some(keys);
                    }
                    let these = if picked.contains(&c) && picked.len() > 1 { picked.clone() } else { vec![c] };
                    let words = if these.len() > 1 { format!("Delete {} columns", these.len()) } else { format!("Delete column {}", c + 1) };
                    if grid.cols > 1 && danger_button(ui, label(icon::TRASH, &words)).on_hover_text("Their clips on every layer go; the columns after move left (Undo brings them back)").clicked() {
                        out.delete_columns = Some(these);
                        ui.ctx().data_mut(|d| d.remove_temp::<Vec<usize>>(picked_columns_key()));
                        ui.close();
                    }
                });

                let previewing = grid.preview_column == Some(c);
                let glyph = if previewing { icon::STOP } else { icon::PLAY };
                let response = ui.add_enabled_ui(grid.populated[c] || previewing, |ui| {
                    let button = egui::Button::selectable(previewing, label(glyph, "Preview")).truncate();
                    ui.add_sized([grid.cell.x, CONTROL_H], button)
                }).inner;
                let tip = if previewing { "Stop column preview" } else { "Play this column in the Column Preview panel, without sound and off the output" };
                if response.on_hover_text(tip).clicked() {
                    out.preview_column = Some(c);
                }

                ui.horizontal(|ui| {
                    let width = (grid.cell.x - ui.spacing().item_spacing.x) * 0.5;
                    for side in [CrossGroup::A, CrossGroup::B] {
                        let selected = grid.column_sides[c] == side;
                        let button = egui::Button::selectable(selected, side.name()).truncate();
                        let tip = if selected {
                            "Use each layer's crossfader side".into()
                        } else {
                            format!("Route every clip in this column to crossfader side {}", side.name())
                        };
                        if ui.add_sized([width, CONTROL_H], button).on_hover_text(tip).clicked() {
                            out.column_side = Some((c, if selected { CrossGroup::None } else { side }));
                        }
                    }
                });
            });
        }
        ui.ctx().data_mut(|d| {
            let id = egui::Id::new(OFFSCREEN_LIVE);
            if let Some(c) = hidden {
                d.insert_temp(id, c);
            } else {
                d.remove::<usize>(id);
            }
        });
    });
}

/// One layer's row of clip cells (`idx` = its index in `comp.layers`).
pub(crate) fn clip_cells(ui: &mut egui::Ui, grid: &Grid, cx: &mut CellCtx, layer: &mut LayerState, idx: usize, out: &mut RowOut) {
    for c in 0..grid.cols {
        let clip = layer.clips.get(c);
        let filled = clip.is_some_and(|k| !k.is_empty());
        // A full cell can be dragged to another (Option: a copy).
        let (rect, resp) = ui.allocate_exact_size(grid.cell, if filled { Sense::click_and_drag() } else { Sense::click() });
        if filled {
            resp.dnd_set_drag_payload(ClipDrag { layer: layer.id, slot: c });
        }
        let carried_clip = resp.dnd_hover_payload::<ClipDrag>().is_some_and(|d| *d != ClipDrag { layer: layer.id, slot: c });
        if ui.is_rect_visible(rect) {
            cx.clip_cells.push((rect, layer.id, c));
        }
        let active = grid.playing_voices.contains(&(layer.id, c)) || clip.is_some_and(|k| !k.is_empty() && layer.active_clip == Some(k.id));
        // An effect tile needs a clip to go on; a source tile can fill an empty cell.
        let takes = |d: &crate::explorer::PaletteDrag| d.generator.is_some() || clip.is_some_and(|k| !k.is_empty());
        let chosen = grid.selected_clip == Some((layer.id, c)) || cx.also_clips.contains(&(layer.id, c));
        let thumb_rect = egui::Rect::from_min_size(rect.min, egui::vec2(grid.cell.x, grid.cell.x / grid.aspect));
        let p = ui.painter();
        let empty = ui.visuals().extreme_bg_color;
        p.rect_filled(rect, 4.0, if active { crate::theme::tint(empty, 0.14) } else { empty });
        match clip {
            Some(k) if !k.is_empty() => {
                let tex = (!k.thumb.is_empty()).then(|| cx.thumbs.get(&k.thumb)).flatten().or_else(|| {
                    // Generators render a still, animated while hovered.
                    if let Some((key, preview)) = generator_preview(k) {
                        cx.preview_wants.push((key.clone(), preview, resp.hovered()));
                        crate::app::preview_lookup(cx.preview_keys, cx.preview_textures, &key)
                    } else {
                        clip_still(cx.thumbs, &cx.ctx, k, (crate::thumbs::THUMB_W, grid.thumb_h)).map(|(tex, _)| tex)
                    }
                });
                match tex {
                    Some(t) => paint_texture(p, t, thumb_rect),
                    None => {
                        p.rect_filled(thumb_rect, 4.0, crate::theme::PICTURE_BG);
                        // Long names (imported clips) stay inside their own grid.cell; sound files get a note.
                        let label: String = if crate::media::is_sound_file(&k.source.label()) {
                            format!("{} {}", icon::MUSIC_NOTES, k.source.label().chars().take(13).collect::<String>())
                        } else {
                            k.source.label().chars().take(16).collect()
                        };
                        p.with_clip_rect(thumb_rect).text(thumb_rect.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(11.0), crate::theme::ON_PICTURE);
                    }
                }
                // Its file isn't there right now (the drive unplugged): said on the picture.
                if let SourceSpec::Image { path: Some(pth), .. } | SourceSpec::Movie { path: Some(pth), .. } = &k.source
                    && crate::ui::file_away(pth)
                {
                    crate::ui::away_mark(p, thumb_rect, crate::ui::plays_away(pth));
                }
                let mut name = if k.name.is_empty() { k.source.label() } else { k.name.clone() };
                if name.chars().count() > 14 {
                    name = format!("{}…", name.chars().take(13).collect::<String>());
                }
                // The name on a dark band (readable at any brightness, over any picture).
                let band = egui::Rect::from_min_max(egui::pos2(rect.left(), thumb_rect.bottom().min(rect.bottom() - 15.0)), rect.right_bottom());
                p.rect_filled(band, egui::CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 }, crate::theme::PICTURE_BG);
                p.text(egui::pos2(rect.left() + 6.0, rect.bottom() - 2.0), egui::Align2::LEFT_BOTTOM, name, egui::FontId::proportional(10.5), crate::theme::ON_PICTURE);
                let badge = match k.trigger {
                    TriggerMode::Normal => None,
                    TriggerMode::Toggle => Some("T"),
                    TriggerMode::Flash => Some("F"),
                    TriggerMode::Piano => Some("P"),
                };
                // S = keeps its own speed, loop and direction; wand = has its own effects.
                let own = if k.own.is_some() { "S" } else { "" };
                let fx = if !k.effects.is_empty() || k.own.as_ref().is_some_and(|o| o.with_effects) { format!(" {}", icon::MAGIC_WAND) } else { String::new() };
                let badge = format!("{}{own}{fx}", badge.unwrap_or("")).trim_start().to_string();
                if !badge.is_empty() {
                    p.text(egui::pos2(rect.right() - 4.0, rect.top() + 3.0), egui::Align2::RIGHT_TOP, badge, egui::FontId::monospace(11.0), accent());
                }
            }
            _ => {
                p.text(rect.center(), egui::Align2::CENTER_CENTER, "+", egui::FontId::proportional(18.0), ui.visuals().weak_text_color());
            }
        }
        let stroke = if grid.drag_at.is_some_and(|p| rect.contains(p)) {
            // Files from the Finder land here (and fill the row to the right).
            Stroke::new(2.5, crate::theme::MAPPED)
        } else if chosen {
            Stroke::new(2.0, ui.visuals().strong_text_color())
        } else if active {
            Stroke::new(2.5, accent())
        } else if carried_clip {
            // A clip from another cell lands here (and swaps with this one).
            Stroke::new(2.0, accent())
        } else if resp.dnd_hover_payload::<MediaDrag>().is_some() || resp.dnd_hover_payload::<super::SourceDrag>().is_some() || resp.dnd_hover_payload::<crate::explorer::PaletteDrag>().is_some_and(|d| takes(&d)) {
            // Something carried over it lands here.
            Stroke::new(1.5, accent().gamma_multiply(0.7))
        } else if resp.hovered() {
            // Under the pointer: a quiet frame, never the accent (that's the playing clip's).
            Stroke::new(1.0, crate::theme::faint())
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        p.rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);
        // Playing: a filled tag with the play mark in its top-left corner, so the live clip reads at a glance.
        if active {
            let tag = egui::Rect::from_min_size(rect.left_top() + egui::vec2(5.0, 3.0), egui::vec2(16.0, 14.0));
            p.rect_filled(tag, 3.0, accent());
            p.text(tag.center(), egui::Align2::CENTER_CENTER, icon::PLAY, egui::FontId::proportional(10.0), crate::theme::PICTURE_BG);
        }
        // What kind of clip it is: a stripe down its left edge in that kind's color.
        if let Some(h) = clip.and_then(|k| crate::theme::Hue::of_source(&k.source)) {
            let stripe = egui::Rect::from_min_max(rect.left_top() + egui::vec2(1.0, 4.0), egui::pos2(rect.left() + 4.0, rect.bottom() - 4.0));
            p.rect_filled(stripe, 1.5, h.color());
        }
        // A muted clip says so on its grid.cell.
        if clip.is_some_and(|k| k.muted) {
            let at = rect.right_top() + egui::vec2(-4.0, 4.0);
            p.text(at, egui::Align2::RIGHT_TOP, icon::SPEAKER_SIMPLE_X, egui::FontId::proportional(12.0), crate::theme::WARN);
        }
        if let Some(m) = crate::ui::drop_payload::<MediaDrag>(&resp) {
            out.set_cell = Some((idx, c, m.0));
        }
        if let Some(d) = crate::ui::drop_payload::<super::SourceDrag>(&resp) {
            out.set_source = Some((idx, c, (*d).clone()));
        }
        if let Some(d) = crate::ui::drop_payload::<crate::explorer::PaletteDrag>(&resp).filter(|d| takes(d)) {
            out.palette = Some((layer.id, c, *d));
        }
        if let Some(d) = crate::ui::drop_payload::<ClipDrag>(&resp) {
            let copy = ui.input(|i| i.modifiers.alt);
            out.move_clip = Some(((d.layer, d.slot), (layer.id, c), copy));
        }
        if resp.clicked() {
            let cell = (layer.id, c);
            if grid.adding && filled && let Some(primary) = grid.selected_clip.filter(|s| *s != cell) {
                if let Some(i) = cx.also_clips.iter().position(|&s| s == cell) {
                    cx.also_clips.remove(i);
                } else {
                    cx.also_clips.push(cell);
                }
                out.picked = Some(primary);
            } else {
                cx.also_clips.clear();
                out.picked = Some(cell);
                if !filled && !grid.adding && layer.source != SourceSpec::None {
                    out.capture = Some(cell);
                }
            }
        }
        mapped_badge(ui, &resp, &ControlTarget::TriggerClip { layer: layer.id, slot: c });
        let is_movie = clip.is_some_and(|k| matches!(k.source, SourceSpec::Movie { path: Some(_), .. }));
        resp.right_menu(|ui| {
            if let Some(act) = clip_editor(ui, layer, c, filled, is_movie) {
                match act {
                    ClipAct::MatchBeat => out.beat = Some((layer.id, c)),
                    ClipAct::StoreCurrent => out.use_current = Some((idx, c)),
                    ClipAct::Clear => out.clear = Some((idx, c)),
                    ClipAct::Thumbnail => out.thumb_req = Some((layer.id, c)),
                    ClipAct::Favorite => out.favorite = Some((layer.id, c)),
                }
                ui.close();
            }
        });
    }
}

pub(crate) fn generator_preview(clip: &Clip) -> Option<(String, PreviewItem)> {
    let SourceSpec::Generator(id) = &clip.source else { return None };
    let key = format!("clip:{}:{id}:{:x}", clip.id, hash_values(&clip.generator_values));
    Some((key, PreviewItem::Clip(id.clone(), clip.generator_values.clone())))
}

/// A clip's own source picture. File thumbnails decode in the background and never start a layer player.
pub(crate) fn clip_still(thumbs: &mut crate::thumbs::Thumbs, ctx: &egui::Context, clip: &Clip, (w, h): (u32, u32)) -> Option<(egui::TextureId, f32)> {
    match &clip.source {
        SourceSpec::Image { path: Some(path), .. } | SourceSpec::Movie { path: Some(path), .. } => {
            let tex = thumbs.get(path)?;
            Some((tex, thumbs.aspect(path).unwrap_or(w as f32 / h as f32)))
        }
        SourceSpec::Text(style) => {
            let key = format!("text:{w}x{h}:{:x}", hash_text(style));
            let tex = thumbs.get_or_build(ctx, &key, || {
                let img = crate::text::render(style, w, h).ok()?;
                Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], &img.into_raw()))
            })?;
            Some((tex, w as f32 / h as f32))
        }
        _ => None,
    }
}

/// Applies clip edits and selection, and plays or stops a column when its header was clicked.
pub(crate) fn apply_row_out(ui: &egui::Ui, st: &mut State, out: RowOut, now: f64) {
    if let Some(cols) = &out.delete_columns {
        st.comp.delete_columns(cols);
        // (The columns after moved left: a preview of one of them would show another now.)
        st.column_preview = None;
    }
    if let Some(on) = out.number_keys {
        st.comp.launch.number_keys = on;
    }
    if let Some(id) = out.stop {
        st.stop_clips(id, now);
    }
    if let Some((layer, c)) = out.favorite {
        apply_clip_act(st, layer, c, ClipAct::Favorite);
    }
    // A media bin item or a live input dropped on a cell: that cell's clip (the way any clips are placed).
    let dropped = out.set_cell
        .and_then(|(idx, c, m)| st.comp.media_bin.get(m).map(|item| (idx, c, item.name.clone(), crate::media::spec_for_path(&item.path))))
        .or(out.set_source.map(|(idx, c, d)| (idx, c, d.name, d.source)));
    if let Some((idx, c, name, source)) = dropped
        && let Some(id) = st.comp.layers.get(idx).map(|l| l.id)
    {
        st.comp.place_clips(id, c, vec![(name, source)]);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some((layer, c)) = out.beat {
            st.match_beat(crate::media::rhythm::MatchTarget::Clip(layer, c));
        }
        if let Some(layer) = out.beat_row {
            st.match_beat_all(layer);
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (out.beat, out.beat_row);
    // (Locked: the grid plays clips, it doesn't rearrange them.)
    if let Some((from, to, copy)) = out.move_clip.filter(|_| !st.controls_locked)
        && st.comp.move_clip(from, to, copy)
    {
        st.selected = Some(to.0);
        st.selected_clip = Some(to);
        st.also_clips.clear();
    }
    // (Locked: the grid plays clips, it doesn't fill them.)
    if let Some((layer, c)) = out.capture.filter(|_| !st.controls_locked) {
        capture_current(st, layer, c);
    }
    if let Some((layer, c)) = out.picked {
        st.selected = Some(layer);
        st.selected_clip = Some((layer, c));
        st.also_selected.clear();
        super::inspect::show_layer(ui.ctx(), st);
        st.open_tab = Some(Tab::Inspector);
    }
    if let Some((layer, c, drag)) = out.palette {
        crate::explorer::drop_on_clip(ui.ctx(), st, drag, layer, c);
    }
    if let Some((idx, c)) = out.use_current
        && let Some(id) = st.comp.layers.get(idx).map(|l| l.id)
    {
        apply_clip_act(st, id, c, ClipAct::StoreCurrent);
    }
    match out.row_midi {
        Some((id, RowAct::Map(ch, note))) => {
            st.comp.map_clip_row(id, ch, note);
            st.notice = Some(format!("Clip row on MIDI channel {} from note {note}", ch + 1));
        }
        Some((id, RowAct::Shift(by))) => st.comp.shift_clip_row(id, by),
        #[cfg(not(target_arch = "wasm32"))]
        Some((id, RowAct::ExportBank)) => {
            let name = st.comp.layer(id).map_or_else(|| "Clips".to_string(), |l| format!("{} clips", l.name));
            st.dialogs.save_file(crate::dialogs::Purpose::ExportBank(id), ("Clip bank", &["json"]), &format!("{name}.json"));
        }
        #[cfg(not(target_arch = "wasm32"))]
        Some((id, RowAct::ImportBank)) => st.dialogs.pick_file(crate::dialogs::Purpose::ImportBank(id), Some(("Clip bank", &["json"]))),
        // (The web build has no file dialogs.)
        #[allow(unreachable_patterns)]
        _ => {}
    }
    if let Some(id) = out.fill_row {
        st.quick_on(crate::app::Quick::Fill, Some(id), now);
    }
    if out.thumb_req.is_some() {
        st.clip_thumb_request = out.thumb_req;
    }
    if let Some((idx, c)) = out.clear
        && let Some(id) = st.comp.layers.get(idx).map(|l| l.id)
    {
        apply_clip_act(st, id, c, ClipAct::Clear);
    }
    if let Some((col, side)) = out.column_side {
        st.comp.set_column_cross_group(col, side);
    }
    if let Some(col) = out.preview_column {
        st.toggle_column_preview(col, now);
    }
    if let Some(col) = out.column {
        st.trigger(Trigger::Column(col), now);
    }
}

/// Text put on the system clipboard with copied clips, so Cmd+V comes back to the app as a paste (egui only reports
/// a paste when the clipboard has text). A paste of any other text leaves the grid alone.
fn clip_clipboard_text(n: usize) -> String {
    format!("Phosphor: {n} clip{}", if n == 1 { "" } else { "s" })
}

/// Keys on the clip grid while the pointer is over it (`area`) and nobody is typing: Delete / Backspace clears the
/// selected clips, Cmd+X cuts them, Cmd+C copies them, Cmd+V pastes at the selected cell (keeping their layout).
pub(crate) fn grid_keys(ui: &egui::Ui, st: &mut State, area: egui::Rect) {
    if st.controls_locked || !ui.rect_contains_pointer(area) || ui.ctx().egui_wants_keyboard_input() || super::designer_owns_keys(ui.ctx()) {
        return;
    }
    let Some(primary) = st.selected_clip else { return };
    let (delete, cut, copy, paste) = ui.input_mut(|i| {
        let delete = i.consume_key(egui::Modifiers::NONE, egui::Key::Delete) | i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace);
        let has = |want: fn(&egui::Event) -> bool| i.events.iter().any(want);
        let paste = i.events.iter().find_map(|e| match e {
            egui::Event::Paste(text) => Some(text.clone()),
            _ => None,
        });
        (delete, has(|e| matches!(e, egui::Event::Cut)), has(|e| matches!(e, egui::Event::Copy)), paste)
    });
    let mut cells: Vec<(u64, usize)> = std::iter::once(primary).chain(st.also_clips.iter().copied()).collect();
    cells.dedup();
    let index = |comp: &phosphor_engine::Composition, id: u64| comp.layers.iter().position(|l| l.id == id);
    if cut || copy {
        let Some(base) = index(&st.comp, primary.0) else { return };
        let copied: Vec<_> = cells.iter().filter_map(|&(layer, slot)| {
            let clip = st.comp.layer(layer)?.clips.get(slot).filter(|k| !k.is_empty())?.clone();
            Some((index(&st.comp, layer)? as isize - base as isize, slot as isize - primary.1 as isize, clip))
        }).collect();
        if copied.is_empty() {
            return;
        }
        ui.ctx().copy_text(clip_clipboard_text(copied.len()));
        st.notice = Some(format!("{} {}: click a cell and press {} to paste", if cut { "Cut" } else { "Copied" }, clip_clipboard_text(copied.len()).trim_start_matches("Phosphor: "), crate::menu::with_command("V")));
        st.clip_clipboard = copied;
        if cut {
            for (layer, slot) in cells {
                apply_clip_act(st, layer, slot, ClipAct::Clear);
            }
            st.selected_clip = Some(primary);
        }
    } else if let Some(text) = paste {
        if st.clip_clipboard.is_empty() || text != clip_clipboard_text(st.clip_clipboard.len()) {
            return;
        }
        let Some(base) = index(&st.comp, primary.0) else { return };
        let mut pasted = Vec::new();
        for (dl, ds, clip) in st.clip_clipboard.clone() {
            let (Some(at), Ok(slot)) = (base.checked_add_signed(dl), usize::try_from(primary.1 as isize + ds)) else { continue };
            let Some(layer) = st.comp.layers.get(at).map(|l| l.id) else { continue };
            let clip = st.comp.adopt_clip(clip);
            st.comp.put_clip((layer, slot), clip);
            pasted.push((layer, slot));
        }
        st.also_clips = pasted.iter().copied().filter(|cell| *cell != primary).collect();
    } else if delete {
        for (layer, slot) in std::mem::take(&mut st.also_clips).into_iter().chain([primary]) {
            apply_clip_act(st, layer, slot, ClipAct::Clear);
        }
    }
}

/// What the layer shows now goes into its empty cell `c`. A source or file put straight on the layer (in no cell)
/// lands there and that cell becomes the playing one: the same picture, now on the shelf to come back to. While
/// the layer plays a clip (one of its cells, or another lane's through its voices), that clip is copied in with
/// its own look and the clip playing stays the one playing. The copy's effects are copies of their own (fresh
/// ids), so changing one cell's effects never changes the other's.
pub(crate) fn capture_current(st: &mut State, layer: u64, c: usize) {
    let Some(l) = st.comp.layer(layer) else { return };
    if l.source == SourceSpec::None || l.clips.get(c).is_some_and(|k| !k.is_empty()) {
        return;
    }
    let owner = match l.clip_effects_from {
        phosphor_engine::EffectsOwner::Clip(id) => Some(id),
        _ => None,
    };
    // (After a reopen only the effects still say which clip plays: the playing clip isn't saved.)
    let playing = l.active_clip.or(owner);
    let mut clip = playing
        .and_then(|id| st.comp.layers.iter().flat_map(|l| &l.clips).find(|k| k.id == id && !k.is_empty()))
        .cloned()
        .unwrap_or_default();
    if clip.is_empty() {
        clip.name = l.name.clone();
    }
    // What it shows now (a tweak since it started included).
    clip.source = l.source.clone();
    clip.generator_values = l.generator_values.clone();
    clip.mods = l.generator_mods.clone();
    clip.effects = l.clip_effects.clone();
    // (Its own picture comes when the grid next draws it, not the clip it was copied from.)
    clip.thumb = String::new();
    let clip = st.comp.adopt_clip(clip);
    let id = clip.id;
    let Some(l) = st.comp.layer_mut(layer) else { return };
    *l.clip_slot_mut(c) = clip;
    if playing.is_none() {
        l.active_clip = Some(id);
        // (Now a clip that plays: a collection it was going through, or a flash to go back from, ends here, as
        // when a column plays a clip.)
        l.collection = None;
        l.flash_return = None;
    }
}

/// Bank letters: A–Z, then AA, AB…
fn bank_name(i: usize) -> String {
    let letter = |n: usize| char::from(b'A' + (n % 26) as u8);
    if i < 26 { letter(i).to_string() } else { format!("{}{}", letter(i / 26 - 1), letter(i % 26)) }
}

fn hash_values(values: &[f32]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for v in values {
        v.to_bits().hash(&mut h);
    }
    h.finish()
}

fn hash_text(style: &phosphor_engine::TextStyle) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    crate::app::stills::hash_debug(style, &mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::{CellCtx, Grid, RowOut, clip_cells, column_headers};
    use eframe::egui;
    use phosphor_engine::{Composition, CrossGroup, SourceSpec};

    #[test]
    fn clicking_clip_cells_only_picks_them() {
        use phosphor_engine::{Clip, LayerState, TriggerMode};
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 100.0));
        let grid = Grid {
            cols: 5, bank: 0, cell: egui::vec2(96.0, 70.0), aspect: 16.0 / 9.0, thumb_h: 135,
            drag_at: None, adding: false, selected_clip: None, has_layers: true,
            live: vec![true, false, false, false, false], populated: vec![true; 5], preview_column: None,
            column_sides: vec![Default::default(); 5], playing_voices: Default::default(), number_keys: true,
        };
        let clips = [TriggerMode::Normal, TriggerMode::Toggle, TriggerMode::Flash, TriggerMode::Piano].into_iter().enumerate()
            .map(|(i, trigger)| Clip { id: i as u64 + 20, source: SourceSpec::Generator("solid".into()), trigger, ..Default::default() }).collect();
        let mut layer = LayerState { id: 8, source: SourceSpec::Generator("solid".into()), active_clip: Some(20), clips, ..Default::default() };
        let original = layer.clone();
        let mut thumbs = crate::thumbs::Thumbs::new();
        let mut paint = |events| {
            let mut cells = Vec::new();
            let mut out = RowOut::default();
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                let mut cx = CellCtx {
                    thumbs: &mut thumbs, clip_cells: &mut cells, preview_wants: &mut Vec::new(), preview_keys: &mut Vec::new(),
                    preview_textures: &mut Vec::new(), also_clips: &mut Vec::new(), ctx: ctx.clone(),
                };
                ui.horizontal(|ui| clip_cells(ui, &grid, &mut cx, &mut layer, 0, &mut out));
            }).textures_delta.clear();
            (cells, out)
        };
        let (cells, _) = paint(Vec::new());
        assert_eq!(cells.len(), 5);
        for (rect, row, slot) in cells {
            let pos = rect.center();
            let click = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            let (_, press) = paint(vec![egui::Event::PointerMoved(pos), click(true)]);
            assert!(press.picked.is_none() && press.column.is_none());
            let (_, release) = paint(vec![click(false)]);
            assert_eq!(release.picked, Some((row, slot)));
            assert!(release.column.is_none() && release.stop.is_none() && release.use_current.is_none());
        }
        assert_eq!(layer, original);
    }

    /// Dragging a full cell onto another asks to move it there (with Option held: to copy it); an empty cell can't be
    /// dragged.
    #[test]
    fn dragging_a_clip_onto_another_cell_moves_or_copies_it() {
        use phosphor_engine::{Clip, LayerState};
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 100.0));
        let grid = Grid {
            cols: 4, bank: 0, cell: egui::vec2(96.0, 70.0), aspect: 16.0 / 9.0, thumb_h: 135,
            drag_at: None, adding: false, selected_clip: None, has_layers: true,
            live: vec![false; 4], populated: vec![true; 4], preview_column: None,
            column_sides: vec![Default::default(); 4], playing_voices: Default::default(), number_keys: true,
        };
        let clips = vec![Clip { id: 20, source: SourceSpec::Generator("solid".into()), ..Default::default() }];
        let mut layer = LayerState { id: 8, clips, ..Default::default() };
        let mut thumbs = crate::thumbs::Thumbs::new();
        let mut paint = |events: Vec<egui::Event>, modifiers: egui::Modifiers| {
            let mut cells = Vec::new();
            let mut out = RowOut::default();
            let events = std::iter::once(egui::Event::ModifiersChanged(modifiers)).chain(events).collect();
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                let mut cx = CellCtx {
                    thumbs: &mut thumbs, clip_cells: &mut cells, preview_wants: &mut Vec::new(), preview_keys: &mut Vec::new(),
                    preview_textures: &mut Vec::new(), also_clips: &mut Vec::new(), ctx: ctx.clone(),
                };
                ui.horizontal(|ui| clip_cells(ui, &grid, &mut cx, &mut layer, 0, &mut out));
            }).textures_delta.clear();
            (cells, out)
        };
        let none = egui::Modifiers::NONE;
        let (cells, _) = paint(Vec::new(), none);
        let (from, to, empty) = (cells[0].0.center(), cells[2].0.center(), cells[1].0.center());
        for alt in [false, true] {
            let modifiers = egui::Modifiers { alt, ..Default::default() };
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
            paint(vec![egui::Event::PointerMoved(from), button(from, true)], modifiers);
            for step in 1..=4 {
                paint(vec![egui::Event::PointerMoved(from + (to - from) * step as f32 / 4.0)], modifiers);
            }
            let (_, out) = paint(vec![button(to, false)], modifiers);
            assert_eq!(out.move_clip, Some(((8, 0), (8, 2), alt)));
            assert!(out.picked.is_none(), "a drag is not a click");
            paint(Vec::new(), none);
        }
        paint(vec![egui::Event::PointerMoved(empty), egui::Event::PointerButton { pos: empty, button: egui::PointerButton::Primary, pressed: true, modifiers: none }], none);
        paint(vec![egui::Event::PointerMoved(to)], none);
        let (_, out) = paint(vec![egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: none }], none);
        assert!(out.move_clip.is_none(), "an empty cell carries nothing");
    }

    /// A layer showing something that's in none of its cells (a file dropped on the layer): a click on an empty cell
    /// puts it there. Once it's in a cell, or on a full cell, a click only selects.
    #[test]
    fn a_click_on_an_empty_cell_keeps_what_the_layer_shows() {
        use phosphor_engine::{Clip, LayerState};
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 100.0));
        let grid = Grid {
            cols: 4, bank: 0, cell: egui::vec2(96.0, 70.0), aspect: 16.0 / 9.0, thumb_h: 135,
            drag_at: None, adding: false, selected_clip: None, has_layers: true,
            live: vec![false; 4], populated: vec![true; 4], preview_column: None,
            column_sides: vec![Default::default(); 4], playing_voices: Default::default(), number_keys: true,
        };
        let clips = vec![Clip { id: 20, source: SourceSpec::Generator("solid".into()), ..Default::default() }];
        let mut layer = LayerState { id: 8, clips, source: SourceSpec::Generator("plasma".into()), ..Default::default() };
        let mut thumbs = crate::thumbs::Thumbs::new();
        let mut click = |layer: &mut LayerState, cell: usize| {
            let mut out = RowOut::default();
            for pressed in [None, Some(true), Some(false)] {
                let mut cells = Vec::new();
                out = RowOut::default();
                let at = egui::pos2(48.0 + cell as f32 * 104.0, 35.0);
                let events = match pressed {
                    None => vec![egui::Event::PointerMoved(at)],
                    Some(p) => vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: p, modifiers: Default::default() }],
                };
                ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                    let mut cx = CellCtx {
                        thumbs: &mut thumbs, clip_cells: &mut cells, preview_wants: &mut Vec::new(), preview_keys: &mut Vec::new(),
                        preview_textures: &mut Vec::new(), also_clips: &mut Vec::new(), ctx: ctx.clone(),
                    };
                    ui.horizontal(|ui| clip_cells(ui, &grid, &mut cx, layer, 0, &mut out));
                }).textures_delta.clear();
            }
            out
        };
        let out = click(&mut layer, 2);
        assert_eq!((out.picked, out.capture), (Some((8, 2)), Some((8, 2))));
        let out = click(&mut layer, 0);
        assert_eq!((out.picked, out.capture), (Some((8, 0)), None), "a full cell only selects");
        layer.active_clip = Some(20);
        let out = click(&mut layer, 2);
        assert_eq!((out.picked, out.capture), (Some((8, 2)), Some((8, 2))), "playing a cell: that clip is copied in");
    }

    #[test]
    fn column_header_side_toggles_without_triggering_playback() {
        let ctx = egui::Context::default();
        let mut grid = Grid {
            cols: 2, bank: 0, cell: egui::vec2(96.0, 70.0), aspect: 16.0 / 9.0, thumb_h: 135,
            drag_at: None, adding: false, selected_clip: None, has_layers: true,
            live: vec![true, false], populated: vec![true; 2], preview_column: None,
            column_sides: vec![CrossGroup::None; 2], playing_voices: Default::default(), number_keys: true,
        };
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 120.0));
        let paint = |grid: &Grid, events| {
            let mut out = RowOut::default();
            let mut frame = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                column_headers(ui, grid, 108.0, &mut out);
            });
            frame.textures_delta.clear();
            (frame.shapes, out)
        };
        let (shapes, _) = paint(&grid, Vec::new());
        let positions: Vec<_> = shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "B" => Some(text.pos + text.galley.size() * 0.5),
            _ => None,
        }).collect();
        assert_eq!(positions.len(), 2);
        let pos = positions[1];
        let pointer = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        for side in [CrossGroup::B, CrossGroup::None] {
            paint(&grid, vec![egui::Event::PointerMoved(pos), pointer(true)]);
            let (_, out) = paint(&grid, vec![pointer(false)]);
            assert_eq!(out.column_side, Some((1, side)));
            assert!(out.column.is_none());
            grid.column_sides[1] = side;
        }
        let positions: Vec<_> = shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().ends_with("Preview") => Some(text.pos + text.galley.size() * 0.5),
            _ => None,
        }).collect();
        assert_eq!(positions.len(), 2);
        let pos = positions[1];
        let pointer = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        paint(&grid, vec![egui::Event::PointerMoved(pos), pointer(true)]);
        let (_, out) = paint(&grid, vec![pointer(false)]);
        assert_eq!(out.preview_column, Some(1));
        assert!(out.column.is_none() && out.column_side.is_none());
    }

    /// Headers follow all live columns, even when their clips share one row.
    #[test]
    fn playing_columns_light_independently() {
        let mut comp = Composition::default();
        let id = comp.add_layer().id;
        let gens = (0..4).map(|i| (format!("g{i}"), SourceSpec::Generator("plasma".into()))).collect();
        comp.place_clips(id, 0, gens);
        assert_eq!(super::live_columns(&comp, 4), vec![false; 4]);
        comp.trigger_clip(id, 2, 0.0);
        assert_eq!(super::live_columns(&comp, 4), vec![false, false, true, false]);
        assert_eq!(super::live_columns(&comp, 2), vec![false, false], "past the grid's columns: nothing to light");
        comp.trigger_column(1, 1.0);
        assert_eq!(super::live_columns(&comp, 4), vec![false, true, true, false]);
        comp.trigger_column(2, 2.0);
        assert_eq!(super::live_columns(&comp, 4), vec![false, true, false, false]);
        comp.trigger_column(1, 3.0);
        assert_eq!(super::live_columns(&comp, 4), vec![false; 4]);
    }
}
