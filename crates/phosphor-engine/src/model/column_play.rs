//! A column launch can overlap other columns, even when their clips share a row.

use std::borrow::Cow;

use super::*;

// Below the renderer's transition and clip-chain bits, above ordinary project IDs.
const COLUMN_VOICE: u64 = 1 << 59;

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnVoice {
    row: u64,
    playback: LayerState,
}

impl ColumnVoice {
    fn clip_slot(row: &LayerState, id: u64) -> Option<usize> {
        row.clips.iter().position(|c| c.id == id && !c.is_empty())
    }

    fn slot(&self, row: &LayerState) -> Option<usize> {
        Self::clip_slot(row, self.playback.active_clip?)
    }

    fn is_fading(&self) -> bool {
        self.playback.active_clip.is_none() && self.playback.transition.is_some()
    }

    fn render_layer(&self, comp: &Composition, row: &LayerState) -> Option<LayerState> {
        let active_slot = self.slot(row);
        let clip = active_slot.and_then(|slot| row.clips.get(slot));
        if clip.is_none() && !self.is_fading() {
            return None;
        }
        let mut layer = self.playback.clone();
        // Mixer and placement are shared with the row. The column may choose its own crossfader side.
        (layer.enabled, layer.solo, layer.in_mix, layer.fx_bypass) = (row.enabled, row.solo, row.in_mix, row.fx_bypass);
        (layer.parent, layer.comp, layer.blend, layer.fit) = (row.parent, row.comp, row.blend, row.fit);
        let slot = active_slot.or_else(|| Self::clip_slot(row, layer.transition.as_ref()?.from_clip?));
        layer.group = comp.column_side_or_row(slot, row.group);
        layer.opacity = clip.unwrap_or(&self.playback.clips[0]).opacity.unwrap_or(row.opacity).clamp(0.0, 1.0);
        // (A clip with its own blend mode mixes with it here too.)
        layer.blend = clip.unwrap_or(&self.playback.clips[0]).blend.unwrap_or(row.blend);
        layer.opacity_mod.clone_from(&row.opacity_mod);
        layer.transform.clone_from(&row.transform);
        layer.beat_pulse = row.beat_pulse;
        layer.mixer.clone_from(&row.mixer);
        layer.mixer_values.clone_from(&row.mixer_values);
        (layer.render_scale, layer.render_fps) = (row.render_scale, row.render_fps);
        (layer.muted, layer.volume, layer.volume_follows_opacity, layer.sound_pair) = (row.muted, row.volume, row.volume_follows_opacity, row.sound_pair);
        layer.sound_device.clone_from(&row.sound_device);
        if let Some(clip) = clip {
            layer.generator_values.clone_from(&clip.generator_values);
            layer.generator_mods.clone_from(&clip.mods);
            layer.clip_effects.clone_from(&clip.effects);
            layer.clips[0].muted = clip.muted;
            if let Some(own) = &clip.own {
                layer.apply_clip_settings(own);
            }
        }
        if !clip.unwrap_or(&self.playback.clips[0]).own.as_ref().is_some_and(|s| s.with_effects) {
            layer.effects.clone_from(&row.effects);
        }
        Some(layer)
    }
}

impl Composition {
    /// Column voices showing a source `is` picks stop at once (its file was moved away).
    pub fn drop_voices_showing(&mut self, is: impl Fn(&SourceSpec) -> bool) {
        self.column_voices.retain(|v| !is(&v.playback.source));
    }

    /// Builds a private playback copy with just the clips in this column and their effects and blend settings.
    pub fn column_preview(&self, col: usize) -> Option<Composition> {
        if col >= self.clip_columns {
            return None;
        }
        let layers: Vec<_> = self.layers.iter().filter_map(|row| {
            let clip = row.clips.get(col).filter(|clip| !clip.is_empty())?.clone();
            let mut layer = row.clone();
            layer.source = SourceSpec::None;
            layer.active_clip = None;
            layer.clips.clear();
            layer.clip_effects.clone_from(&clip.effects);
            if clip.own.is_none() && let Some(file) = movie_file(&clip.source) {
                (layer.loop_in, layer.loop_out, layer.loop_beats) = self.file_cut(file);
            }
            layer.play_clip(clip.clone(), 0.0, 0.0);
            layer.clips.push(clip);
            layer.enabled = true;
            layer.in_mix = true;
            layer.solo = false;
            layer.group = CrossGroup::None;
            Some(layer)
        }).collect();
        if layers.is_empty() {
            return None;
        }
        Some(Composition {
            width: self.width,
            height: self.height,
            layers,
            groups: self.groups.clone(),
            comps: self.comps.clone(),
            master_effects: self.master_effects.clone(),
            master_fx_bypass: self.master_fx_bypass,
            bpm: self.bpm,
            master_speed: self.master_speed,
            syphon: false,
            spout: false,
            sound_muted: true,
            ..Default::default()
        })
    }

    pub fn column_cross_group(&self, col: usize) -> CrossGroup {
        self.column_cross_groups.get(&col).copied().unwrap_or_default()
    }

    pub fn set_column_cross_group(&mut self, col: usize, side: CrossGroup) {
        if col >= self.clip_columns {
            return;
        }
        if side == CrossGroup::None {
            self.column_cross_groups.remove(&col);
        } else {
            self.column_cross_groups.insert(col, side);
        }
    }

    fn column_side_or_row(&self, slot: Option<usize>, row_side: CrossGroup) -> CrossGroup {
        match slot.map(|col| self.column_cross_group(col)) {
            Some(side @ (CrossGroup::A | CrossGroup::B)) => side,
            _ => row_side,
        }
    }

    /// Current crossfader gain for a row or one of its simultaneously playing column voices.
    pub fn crossfader_gain(&self, layer: &LayerState) -> f32 {
        // A flattened voice already has its side resolved against the original row's slots.
        let side = if self.column_cross_groups.is_empty() || layer.id & COLUMN_VOICE != 0 {
            layer.group
        } else {
            let slot = self.playing_column(layer).or_else(|| {
                if layer.source != SourceSpec::None {
                    return None;
                }
                self.column_of_clip(layer, layer.transition.as_ref()?.from_clip?)
            });
            self.column_side_or_row(slot, layer.group)
        };
        side.gain(self.crossfader, self.fader_curve)
    }

    pub fn playing_columns(&self) -> impl Iterator<Item = usize> + '_ {
        self.layers.iter().filter_map(|row| self.playing_column(row)).chain(
            self.playing_column_voices().map(|(_, slot)| slot),
        )
    }

    pub fn playing_column_voices(&self) -> impl Iterator<Item = (u64, usize)> + '_ {
        self.column_voices.iter().filter_map(|v| {
            let slot = v.slot(self.layer(v.row)?)?;
            (slot < self.clip_columns).then_some((v.row, slot))
        })
    }

    /// Toggle a column without replacing the clips already playing in other columns.
    pub fn trigger_column(&mut self, col: usize, now: f32) {
        self.launch_column(col, now, true);
    }

    /// Auto Show advances by replacing what is playing on each populated row.
    pub fn advance_column(&mut self, col: usize, now: f32) {
        self.launch_column(col, now, false);
    }

    fn launch_column(&mut self, col: usize, now: f32, toggle: bool) {
        if col >= self.clip_columns {
            return;
        }
        let stopping = toggle && self.playing_columns().any(|slot| slot == col);
        if !stopping && !self.layers.iter().any(|row| row.clips.get(col).is_some_and(|clip| !clip.is_empty())) {
            self.lasers.trigger_column(col);
            return;
        }

        let secs = self.launch_secs();
        let before = self.before_launch();
        let playing: Vec<_> = self.layers.iter().map(|row| self.playing_column(row)).collect();
        if stopping {
            for voice in &mut self.column_voices {
                if self.layers.iter().find(|row| row.id == voice.row).and_then(|row| voice.slot(row)) == Some(col) {
                    voice.playback.stop_playback(now, secs);
                }
            }
        }
        for (i, active) in playing.into_iter().enumerate() {
            let row = &self.layers[i];
            if !stopping && let Some(clip) = row.clips.get(col).filter(|clip| !clip.is_empty()) {
                if toggle && (active.is_some() || self.column_voices.iter().any(|v| v.row == row.id && v.slot(row).is_some())) {
                    let voice = self.start_column_voice(row, clip, now);
                    // Relaunch during a fade: reuse the same resource ID without drawing a second copy.
                    self.column_voices.retain(|v| v.playback.id != voice.playback.id);
                    self.column_voices.push(voice);
                } else {
                    let clip = clip.clone();
                    let row = &mut self.layers[i];
                    row.play_clip(clip, now, secs);
                    row.collection = None;
                    row.flash_return = None;
                    let row_id = row.id;
                    self.stop_column_voices(row_id, now, secs);
                    continue;
                }
            }
            let loose_source = !stopping && active.is_none() && row.in_mix && !row.designer
                && (row.source != SourceSpec::None || row.collection.is_some());
            if (stopping && active == Some(col)) || loose_source {
                self.layers[i].stop_playback(now, secs);
            }
        }
        self.expire_column_voices(now);
        self.settle_cuts(&before);
        if !stopping {
            self.lasers.trigger_column(col);
        }
    }

    fn start_column_voice(&self, row: &LayerState, clip: &Clip, now: f32) -> ColumnVoice {
        let mut playback = LayerState {
            id: COLUMN_VOICE | clip.id,
            name: row.name.clone(),
            rate: row.rate,
            direction: row.direction,
            looping: row.looping,
            black_at_end: row.black_at_end,
            sync_beats: row.sync_beats,
            transition_kind: row.transition_kind,
            transition_effect: row.transition_effect.clone(),
            transition_values: row.transition_values.clone(),
            clip_effects: clip.effects.clone(),
            clips: vec![clip.clone()],
            ..Default::default()
        };
        if clip.own.is_none() && let Some(file) = movie_file(&clip.source) {
            (playback.loop_in, playback.loop_out, playback.loop_beats) = self.file_cut(file);
        }
        playback.play_clip(clip.clone(), now, 0.0);
        ColumnVoice { row: row.id, playback }
    }

    pub fn stop_column_voices(&mut self, row: u64, now: f32, secs: f32) {
        for v in self.column_voices.iter_mut().filter(|v| v.row == row && v.playback.active_clip.is_some()) {
            v.playback.stop_playback(now, secs);
        }
    }

    pub(super) fn expire_column_voices(&mut self, now: f32) {
        self.column_voices.retain_mut(|v| {
            v.playback.expire_transition(now);
            self.layers.iter().find(|row| row.id == v.row).is_some_and(|row| v.is_fading() || v.slot(row).is_some())
        });
    }

    /// The media player and compositor use the same stack. Extra voices stay out of layer panels and project files.
    pub fn with_column_voices(&self) -> Cow<'_, Composition> {
        if self.column_voices.is_empty() {
            return Cow::Borrowed(self);
        }
        let mut comp = self.clone();
        let mut layers = Vec::with_capacity(comp.layers.len() + comp.column_voices.len());
        for row in std::mem::take(&mut comp.layers) {
            let voices: Vec<_> = comp.column_voices.iter().filter(|v| v.row == row.id).filter_map(|v| v.render_layer(&comp, &row)).collect();
            layers.push(row);
            layers.extend(voices);
        }
        comp.column_voices.clear();
        comp.layers = layers;
        Cow::Owned(comp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_sides_persist_and_follow_both_voices_through_a_stop() {
        let mut comp = Composition { crossfader: 0.0, ..Default::default() };
        comp.launch.fade_secs = 1.0;
        let row = comp.add_layer();
        row.volume_follows_opacity = true;
        let id = row.id;
        comp.place_clips(id, 0, vec![
            ("First".into(), SourceSpec::Generator("solid".into())),
            ("Second".into(), SourceSpec::Generator("solid".into())),
        ]);
        comp.set_column_cross_group(0, CrossGroup::B);
        comp.set_column_cross_group(1, CrossGroup::B);
        comp = Composition::from_json(&comp.to_json()).unwrap();
        assert_eq!(comp.column_cross_group(0), CrossGroup::B);
        assert_eq!(comp.column_cross_group(1), CrossGroup::B);
        comp.trigger_column(0, 0.0);
        comp.trigger_column(1, 1.0);
        comp.set_column_cross_group(0, CrossGroup::A);
        {
            let playback = comp.with_column_voices();
            assert_eq!(playback.sound_gain(&playback.layers[0]), 1.0);
            assert_eq!(playback.sound_gain(&playback.layers[1]), 0.0);
        }
        comp.trigger_column(1, 2.0);
        comp.trigger_column(0, 2.25);
        {
            let playback = comp.with_column_voices();
            assert_eq!(playback.crossfader_gain(&playback.layers[0]), 1.0);
            assert_eq!(playback.crossfader_gain(&playback.layers[1]), 0.0);
        }
        comp.layer_mut(id).unwrap().group = CrossGroup::B;
        comp.set_column_cross_group(0, CrossGroup::None);
        comp.set_column_cross_group(1, CrossGroup::None);
        assert_eq!(comp.crossfader_gain(comp.layer(id).unwrap()), 0.0);
        assert!(!comp.to_json().contains("column_cross_groups"));
    }

    #[test]
    fn a_stopped_voice_fades_without_lighting_its_column() {
        let mut comp = Composition::default();
        comp.launch.fade = true;
        comp.launch.fade_secs = 1.0;
        let row = comp.add_layer().id;
        comp.place_clips(row, 1, vec![
            ("Royal Trip".into(), SourceSpec::Generator("royal_trip".into())),
            ("Grid Warp".into(), SourceSpec::Generator("grid_warp".into())),
        ]);
        comp.trigger_column(1, 0.0);
        comp.trigger_column(2, 1.0);
        let direct = comp.add_layer();
        direct.set_generator("plasma");
        let direct_id = direct.id;
        comp.trigger_column(2, 2.0);
        assert_eq!(comp.layer(direct_id).unwrap().source, SourceSpec::Generator("plasma".into()));
        assert_eq!(comp.playing_columns().collect::<Vec<_>>(), vec![1]);
        let playback = comp.with_column_voices();
        assert_eq!(playback.layers.len(), 3);
        assert_eq!(playback.layers[1].transition.as_ref().unwrap().progress(2.5), 0.5);
        comp.expire_transitions(3.0);
        assert_eq!(comp.with_column_voices().layers.len(), 2);
        assert_eq!(Composition::from_json(&comp.to_json()).unwrap().layers.len(), 2);
    }
}
