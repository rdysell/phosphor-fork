//! Audio input analysis: overall level, three bands and a small spectrum, all 0..1 with a fast
//! attack and adjustable release. Feeds the `~` modulations and the Audio panel's meters.

#[derive(Clone, Copy, Debug, Default)]
pub struct AudioAnalysis {
    pub level: f32,
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    /// A beat (kick) was detected this frame.
    pub beat: bool,
    /// Seconds from the latest input sample back to the beat detected this frame.
    pub beat_age: f32,
    /// Bass level at the detected onset, for downbeat tracking.
    pub beat_strength: f32,
    /// 1 on a beat, decaying over ~150 ms.
    pub beat_env: f32,
    /// Estimated tempo (0 until a few beats were heard) and how steady it is (0..1).
    pub bpm: f32,
    pub confidence: f32,
}

/// Envelope follower: how fast a signal rises (attack) and falls (release), in seconds (0 attack = instant).
/// Used by the audio meters, so every audio-driven modulation can snap up on a kick and fade out slowly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Envelope {
    pub attack: f32,
    pub release: f32,
}

impl Default for Envelope {
    fn default() -> Self {
        Self { attack: 0.0, release: 0.15 }
    }
}

impl Envelope {
    /// Moves `s` toward `v` over `dt` seconds.
    pub fn follow(&self, s: &mut f32, v: f32, dt: f32) {
        let time = if v > *s { self.attack } else { self.release };
        *s = if time <= 0.001 { v } else { *s + (v - *s) * (1.0 - (-dt / time).exp()) };
    }
}


/// A tempo put in the range dance music is felt in (78 to 156 BPM) by halving or doubling: kicks heard on the
/// off-beats too read as twice the tempo, and the clock jumped between the two (owner, 2026-12-06: "jumping all over").
#[cfg_attr(not(test), allow(dead_code))] // (The fork's detector reads above 156 BPM; upstream's test keeps it.)
pub fn dance_range(bpm: f32) -> f32 {
    let mut b = bpm;
    if !(b.is_finite() && b > 0.0) {
        return bpm;
    }
    while b >= 156.0 {
        b /= 2.0;
    }
    while b < 78.0 {
        b *= 2.0;
    }
    b
}

/// Kick/beat detection from low-frequency energy, plus a tempo estimate.
///
/// Any bass attack can be a detected beat, so a bass line between the kicks makes the gaps between detected beats
/// half (or a quarter) of the beat. The tempo is therefore found in two steps: the pulse of the kick band over the
/// last few seconds (`pulse_period`) says how long a beat is, then the detected beats that sit that far apart (one,
/// two… beats) give the exact tempo.
pub struct BeatTracker {
    /// Higher = needs a stronger kick (1.2 … 3).
    pub sensitivity: f32,
    avg: f32,
    prev: f32,
    above_threshold: bool,
    since_last: f32,
    /// Seconds since the tracker started (beat times are on this clock).
    clock: f64,
    /// Times of the latest detected beats.
    beat_times: std::collections::VecDeque<f64>,
    /// How sharply the kick band rose, one value per `process` call, for the last `PULSE_SECS`.
    onsets: std::collections::VecDeque<f32>,
    /// The `dt` the onsets were measured at (they are only compared while it stays the same).
    onset_dt: f32,
    env: f32,
    bpm: f32,
    confidence: f32,
}

/// Seconds of kick-band rhythm the beat length is read from.
const PULSE_SECS: f32 = 8.0;
/// The tempo range a beat is looked for in.
const MIN_BPM: f32 = 55.0;
const MAX_BPM: f32 = 210.0;
/// A pulse faster than this whose every other hit is weaker is read as half as fast (see `pulse_period`).
const HALVE_ABOVE_BPM: f32 = 160.0;

impl Default for BeatTracker {
    fn default() -> Self {
        Self {
            sensitivity: 1.5, avg: 0.0, prev: 0.0, above_threshold: false, since_last: f32::INFINITY, clock: 0.0,
            beat_times: Default::default(), onsets: Default::default(), onset_dt: 0.0, env: 0.0, bpm: 0.0, confidence: 0.0,
        }
    }
}

impl BeatTracker {
    /// Feeds one analysis frame (`energy` = bass energy, `dt` seconds since the last call).
    pub fn process(&mut self, energy: f32, dt: f32) -> bool {
        self.since_last += dt;
        self.clock += dt as f64;
        let rising = energy > self.prev;
        let onset = (energy.max(0.0).sqrt() - self.prev.max(0.0).sqrt()).max(0.0);
        self.prev = energy;
        if (dt - self.onset_dt).abs() > self.onset_dt * 0.01 {
            self.onsets.clear();
            self.onset_dt = dt;
        }
        self.onsets.push_back(onset);
        if self.onsets.len() as f32 * dt > PULSE_SECS {
            self.onsets.pop_front();
        }
        let threshold = (self.avg * self.sensitivity).max(1e-6);
        let attack = !self.above_threshold && rising && energy > threshold;
        self.above_threshold = attack || (self.above_threshold && energy > threshold * 0.75);
        let beat = attack && self.since_last > 0.28;
        // ~1 s running average of the bass level.
        let a = 1.0 - (-dt / 1.0f32).exp();
        self.avg += (energy - self.avg) * a;
        if beat {
            if self.since_last >= 2.0 {
                self.beat_times.clear();
            }
            self.beat_times.push_back(self.clock);
            if self.beat_times.len() > 24 {
                self.beat_times.pop_front();
            }
            self.estimate();
            self.since_last = 0.0;
            self.env = 1.0;
        } else {
            self.env *= (-dt / 0.15f32).exp();
            if self.since_last >= 2.0 {
                self.beat_times.clear();
                self.bpm = 0.0;
                self.confidence = 0.0;
            }
        }
        beat
    }

    /// The length of a beat (seconds) in the kick band's rhythm of the last few seconds, or `None` before there
    /// are a few seconds of it.
    ///
    /// The autocorrelation of the onsets peaks at the beat and at every whole multiple and fraction of it that
    /// lines up with hits. From its highest peak (often a bar or two beats, where the whole pattern repeats), it
    /// steps down by halves or thirds while there is still a clear peak: the fastest steady pulse. That pulse is the beat unless it
    /// is fast (over `HALVE_ABOVE_BPM`) and every other hit on it is clearly weaker (kick, bass, kick, bass…): then
    /// those are notes between beats and a beat is two of its steps. (At pop tempos a weaker hit every other beat
    /// is the usual kick on 1 and 3 with a softer 2 and 4, and stays a beat.)
    fn pulse_period(&self) -> Option<f32> {
        let dt = self.onset_dt;
        let n = self.onsets.len();
        if dt <= 0.0 || (n as f32) * dt < 3.0 {
            return None;
        }
        let mean = self.onsets.iter().sum::<f32>() / n as f32;
        let o: Vec<f32> = self.onsets.iter().map(|v| v - mean).collect();
        let lo = ((60.0 / MAX_BPM / dt).floor() as usize).max(2);
        let hi = ((60.0 / MIN_BPM / dt).ceil() as usize).min(n / 2);
        if hi <= lo + 2 {
            return None;
        }
        let acf: Vec<f32> = (0..=hi + 1).map(|lag| {
            if lag < lo - 1 {
                return 0.0;
            }
            o[lag..].iter().zip(&o).map(|(a, b)| a * b).sum::<f32>() / (n - lag) as f32
        }).collect();
        let peak_near = |at: f32| -> Option<usize> {
            let (a, b) = (((at - 2.0).floor() as usize).max(lo), ((at + 2.0).ceil() as usize).min(hi));
            (a <= b).then(|| (a..=b).max_by(|&x, &y| acf[x].total_cmp(&acf[y])))?
        };
        let mut lag = (lo..=hi).max_by(|&a, &b| acf[a].total_cmp(&acf[b]))?;
        if acf[lag] <= 0.0 {
            return None;
        }
        // A half or a third as long is still a clear pulse: that's the beat (the longer one is a bar, half a bar or
        // three beats).
        while let Some(part) = [2.0, 3.0].into_iter().find_map(|d| peak_near(lag as f32 / d).filter(|&p| p < lag && acf[p] >= 0.5 * acf[lag])) {
            lag = part;
        }
        // Between two hops: the top of the parabola through the peak and its neighbours.
        let (y0, y1, y2) = (acf[lag - 1], acf[lag], acf[lag + 1]);
        let bend = y0 - 2.0 * y1 + y2;
        let mut period = lag as f32 + if bend < 0.0 { (0.5 * (y0 - y2) / bend).clamp(-0.5, 0.5) } else { 0.0 };
        while 60.0 / (period * dt) > HALVE_ABOVE_BPM && self.alternates(period) {
            period *= 2.0;
        }
        Some(period * dt)
    }

    /// True when, stepping `period` hops at a time, every other step is clearly weaker than the one before it.
    fn alternates(&self, period: f32) -> bool {
        let bar = 2.0 * period;
        let bins = (bar.round() as usize).max(4);
        let mut fold = vec![0.0f32; bins];
        for (i, v) in self.onsets.iter().enumerate() {
            let phase = (i as f32 % bar) / bar;
            fold[((phase * bins as f32) as usize).min(bins - 1)] += v;
        }
        // Each phase with its neighbours (a hit can land a hop early or late).
        let near = |i: usize| (0..5).map(|k| fold[(i + bins + k - 2) % bins]).sum::<f32>();
        let strong = (0..bins).max_by(|&a, &b| near(a).total_cmp(&near(b))).unwrap_or(0);
        let other = near((strong + bins / 2) % bins);
        other < 0.85 * near(strong)
    }

    /// The tempo from the gaps between detected beats that are a whole number of beats apart (not only neighbours:
    /// with a bass note between two kicks, the kick before is two detections back). Confidence = the share of
    /// beats that have such a beat before them.
    fn estimate(&mut self) {
        if self.beat_times.len() < 5 {
            return;
        }
        let pulse = self.pulse_period();
        let base = match pulse {
            Some(p) => p,
            None => {
                // Not enough rhythm heard yet: the typical gap between neighbouring beats.
                let mut gaps: Vec<f32> = self.beat_times.iter().zip(self.beat_times.iter().skip(1)).map(|(a, b)| (b - a) as f32).collect();
                gaps.sort_by(|a, b| a.total_cmp(b));
                gaps[gaps.len() / 2]
            }
        };
        let times: Vec<f64> = self.beat_times.iter().copied().collect();
        let mut beats = Vec::new();
        let (mut with_room, mut on_grid) = (0, 0);
        for (j, &t) in times.iter().enumerate().skip(1) {
            let mut agreed = false;
            for &before in times[..j].iter().rev() {
                let gap = (t - before) as f32;
                if gap > 2.5 * base {
                    break;
                }
                let k = (gap / base).round();
                if k >= 1.0 && ((gap / k - base) / base).abs() < 0.06 {
                    beats.push(gap / k);
                    agreed = true;
                }
            }
            with_room += 1;
            on_grid += agreed as usize;
        }
        self.confidence = on_grid as f32 / with_room.max(1) as f32;
        if pulse.is_none() {
            // A first guess (a bass note between the kicks can read as twice the tempo): shown, but too unsure for
            // the clock to lock on; once locked it keeps that octave, so it waits for the pulse.
            self.confidence = self.confidence.min(0.5);
        }
        if beats.is_empty() {
            return;
        }
        // The mean, not the median: beat times are quantised to frames (16.7 ms at 60 fps), so a median lands on a
        // whole number of frames (128 BPM reads as 128.6); the mean averages that out.
        let mean = beats.iter().sum::<f32>() / beats.len() as f32;
        self.bpm = 60.0 / mean.max(0.1);
    }

    pub fn reset(&mut self) {
        *self = Self { sensitivity: self.sensitivity, ..Default::default() };
    }

    fn fill(&self, a: &mut AudioAnalysis, beat: bool) {
        a.beat = beat;
        a.beat_env = self.env;
        a.bpm = self.bpm;
        a.confidence = self.confidence;
    }
}

/// How loud the sound is between `lo` and `hi` Hz (0..1), from the analyzer's log-spaced bins (30 Hz–16 kHz).
pub fn band_level(bins: &[f32], lo: f32, hi: f32) -> f32 {
    if bins.is_empty() {
        return 0.0;
    }
    let n = bins.len() as f32;
    let at = |hz: f32| ((hz.clamp(30.0, 16_000.0) / 30.0).ln() / (16_000.0f32 / 30.0).ln() * n) as usize;
    let (a, b) = (at(lo.min(hi)).min(bins.len() - 1), at(lo.max(hi)));
    let b = b.clamp(a + 1, bins.len());
    bins[a..b].iter().sum::<f32>() / (b - a) as f32
}

/// The input that listens to this computer's own sound (every app; no loopback driver): the Mac's through
/// ScreenCaptureKit, Windows' through WASAPI loopback on the default output.
pub const SYSTEM_SOUND: &str = if cfg!(windows) { "This PC's sound (all apps)" } else { "This Mac's sound (all apps)" };
/// Sound inputs named this way are an NDI source's sound ("NDI · STUDIO (OBS)").
pub const NDI_PREFIX: &str = "NDI · ";

pub const FFT_SIZE: usize = 2048;
pub const SPECTRUM_BARS: usize = 32;
/// Spectrum bins handed to shaders (ISF `audioFFT`).
pub const FFT_BINS: usize = 256;
/// Waveform samples handed to shaders (ISF `audio`).
pub const WAVE_SAMPLES: usize = 512;

#[cfg(not(target_arch = "wasm32"))]
pub use native::AudioInput;
#[cfg(target_arch = "wasm32")]
pub use stub::AudioInput;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::VecDeque;
    use std::f32::consts::TAU;
    use std::sync::{Arc, Mutex};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use rustfft::{Fft, FftPlanner, num_complex::Complex};

    use super::{AudioAnalysis, BeatTracker, FFT_SIZE, SPECTRUM_BARS, FFT_BINS, WAVE_SAMPLES};

    type Ring = Arc<Mutex<InputRing>>;

    /// How many samples the ring keeps (made this big up front).
    const RING_LEN: usize = FFT_SIZE * 2;
    /// At most this many play-through samples wait for the next frame (about 1.4 s at 48 kHz): a stalled screen
    /// thread can't make the sound thread's buffer grow.
    const FRESH_MAX: usize = 1 << 16;
    /// Keep a few seconds of kick energy across a slow render. The full audio used by the meters stays small.
    const KICK_HOPS_PER_SECOND: u32 = 100;
    const KICK_BACKLOG: usize = 4 * KICK_HOPS_PER_SECOND as usize;

    struct InputRing {
        frames: VecDeque<[f32; 2]>,
        kicks: KickInput,
    }

    impl Default for InputRing {
        fn default() -> Self {
            Self { frames: VecDeque::with_capacity(RING_LEN), kicks: KickInput::new() }
        }
    }

    impl InputRing {
        fn push(&mut self, rate: u32, frames: impl IntoIterator<Item = [f32; 2]>) {
            if self.kicks.rate != rate {
                self.kicks.reset(rate);
                self.frames.clear();
            }
            let kicks = &mut self.kicks;
            push_newest(&mut self.frames, frames.into_iter().inspect(|&[left, right]| kicks.push((left + right) * 0.5)));
        }
    }

    /// A lightweight kick-band filter at the input sample rate. Each hop is measured in audio samples,
    /// independently of when the interface can draw its next frame.
    struct KickInput {
        rate: u32,
        hop: u32,
        low_alpha: f32,
        high_alpha: f32,
        below_kick: f32,
        low: f32,
        bass: f32,
        power: f32,
        count: u32,
        levels: VecDeque<f32>,
        discontinuity: bool,
    }

    impl KickInput {
        fn new() -> Self {
            let mut input = Self {
                rate: 0, hop: 1, low_alpha: 0.0, high_alpha: 0.0, below_kick: 0.0, low: 0.0, bass: 0.0,
                power: 0.0, count: 0, levels: VecDeque::with_capacity(KICK_BACKLOG), discontinuity: true,
            };
            input.reset(48_000);
            input
        }

        fn reset(&mut self, rate: u32) {
            self.rate = rate.max(1);
            self.hop = (self.rate / KICK_HOPS_PER_SECOND).max(1);
            let alpha = |hz: f32| 1.0 - (-TAU * hz / self.rate as f32).exp();
            self.low_alpha = alpha(130.0);
            self.high_alpha = alpha(40.0);
            (self.below_kick, self.low, self.bass, self.power, self.count) = (0.0, 0.0, 0.0, 0.0, 0);
            self.levels.clear();
            self.discontinuity = true;
        }

        fn push(&mut self, sample: f32) {
            self.below_kick += self.high_alpha * (sample - self.below_kick);
            self.low += self.low_alpha * (sample - self.below_kick - self.low);
            self.bass += self.low_alpha * (self.low - self.bass);
            self.power += self.bass * self.bass;
            self.count += 1;
            if self.count == self.hop {
                if self.levels.len() == KICK_BACKLOG {
                    self.levels.pop_front();
                    self.discontinuity = true;
                }
                self.levels.push_back(self.power / self.hop as f32);
                (self.power, self.count) = (0.0, 0);
            }
        }
    }

    /// Adds samples to the ring, dropping the oldest first so it never grows past `RING_LEN` (no allocation on the
    /// sound thread: the ring was made that big).
    fn push_newest(q: &mut VecDeque<[f32; 2]>, frames: impl IntoIterator<Item = [f32; 2]>) {
        for f in frames {
            if q.len() >= RING_LEN {
                q.pop_front();
            }
            q.push_back(f);
        }
    }

    /// Locks a buffer the sound thread shares, even after a panic elsewhere (a poisoned lock must not panic there:
    /// it would abort the app from inside the system's sound callback).
    fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn log_input_error(e: cpal::Error) {
        log::warn!("audio input: {e}");
    }

    /// An input stream of `T` samples handed on as floats (-1..1), in a buffer kept between calls (sized once, for
    /// the biggest block seen: no allocation on the sound thread after that).
    fn input_as<T>(device: &cpal::Device, config: cpal::StreamConfig, mut push: impl FnMut(&[f32]) + Send + 'static) -> Result<cpal::Stream, cpal::Error>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let mut floats: Vec<f32> = Vec::with_capacity(8192);
        device.build_input_stream(
            config,
            move |d: &[T], _| {
                floats.clear();
                floats.extend(d.iter().map(|s| <f32 as cpal::FromSample<T>>::from_sample_(*s)));
                push(&floats);
            },
            log_input_error,
            None,
        )
    }

    fn device_name(d: &cpal::Device) -> Option<String> {
        d.description().ok().map(|desc| desc.name().to_string())
    }

    // "Make a joyful noise unto the LORD, all the earth: make a loud noise, and rejoice, and sing praise." Psalm 98:4 (KJV)
    pub struct AudioInput {
        stream: Option<cpal::Stream>,
        ring: Ring,
        sample_rate: u32,
        devices: Vec<String>,
        current: Option<String>,
        pub gain: f32,
        /// How the meters (and everything modulated by them) rise and fall.
        pub envelope: super::Envelope,
        fft: Arc<dyn Fft<f32>>,
        window: Vec<f32>,
        raw: Vec<f32>,
        /// `raw` as left and right (shaders' audio pictures).
        stereo: Vec<[f32; 2]>,
        scratch: Vec<Complex<f32>>,
        analysis: AudioAnalysis,
        spectrum: Vec<f32>,
        /// Fine spectrum for shaders (ISF `audioFFT`): log-spaced bins 30 Hz–16 kHz, 0..1.
        bins: Vec<f32>,
        last_update: Option<web_time::Instant>,
        /// Reused every update to process the kick hops without holding the audio input lock.
        kick_levels: VecDeque<f32>,
        /// Analyze samples pushed from the network session instead of a device.
        network: bool,
        /// Analyzing the sound Phosphor plays (movie clips) instead of an input device.
        clips: bool,
        /// This Mac's sound (other apps), from ScreenCaptureKit.
        #[cfg(target_os = "macos")]
        system: Option<crate::screen_capture::SystemSound>,
        /// An NDI source's sound (`NDI_PREFIX` + its name), and the rate it last came at.
        #[cfg(any(target_os = "macos", windows))]
        ndi: Option<(crate::ndi::NdiSound, Arc<std::sync::atomic::AtomicU32>)>,
        pub beats: BeatTracker,
        /// Play-through: hear the input on the sound output (`set_play_through`). New samples since the last frame
        /// wait in `fresh` while it's on.
        through: Option<crate::media::video::sound::PlayThrough>,
        through_on: Arc<std::sync::atomic::AtomicBool>,
        fresh: Arc<Mutex<Vec<[f32; 2]>>>,
        /// `fresh`'s twin: what the last frame handed to play-through (swapped with `fresh` each frame).
        heard: Vec<[f32; 2]>,
        /// LTC (audio timecode) on the first two channels, decoded only while `ltc_on`.
        ltc: Arc<Mutex<Ltc>>,
        ltc_on: Arc<std::sync::atomic::AtomicBool>,
    }

    struct Ltc {
        decoders: [crate::ltc::LtcDecoder; 2],
        clock: crate::ltc::LtcClock,
    }

    impl Ltc {
        fn new(sample_rate: u32) -> Self {
            Self { decoders: [crate::ltc::LtcDecoder::new(sample_rate), crate::ltc::LtcDecoder::new(sample_rate)], clock: Default::default() }
        }
    }

    impl AudioInput {
        pub fn new() -> Self {
            let window = (0..FFT_SIZE).map(|i| 0.5 - 0.5 * (TAU * i as f32 / FFT_SIZE as f32).cos()).collect();
            let mut input = Self {
                stream: None,
                ring: Arc::new(Mutex::new(InputRing::default())),
                sample_rate: 48_000,
                devices: Vec::new(),
                current: None,
                gain: 1.0,
                envelope: Default::default(),
                fft: FftPlanner::new().plan_fft_forward(FFT_SIZE),
                window,
                raw: vec![0.0; FFT_SIZE],
                stereo: vec![[0.0; 2]; FFT_SIZE],
                scratch: vec![Complex::default(); FFT_SIZE],
                analysis: AudioAnalysis::default(),
                spectrum: vec![0.0; SPECTRUM_BARS],
                bins: vec![0.0; FFT_BINS],
                last_update: None,
                kick_levels: VecDeque::with_capacity(KICK_BACKLOG),
                network: false,
                clips: false,
                #[cfg(target_os = "macos")]
                system: None,
                #[cfg(any(target_os = "macos", windows))]
                ndi: None,
                beats: BeatTracker::default(),
                through: None,
                through_on: Default::default(),
                fresh: Default::default(),
                heard: Vec::new(),
                ltc: Arc::new(Mutex::new(Ltc::new(48_000))),
                ltc_on: Default::default(),
            };
            input.refresh_devices();
            input
        }

        pub fn devices(&self) -> &[String] {
            &self.devices
        }

        /// Decode LTC from the input (only while a cue list follows it).
        pub fn set_ltc(&self, on: bool) {
            self.ltc_on.store(on, std::sync::atomic::Ordering::Relaxed);
        }

        /// The audio timecode now (seconds), if LTC is coming in.
        pub fn ltc_time(&self) -> Option<f64> {
            self.ltc.lock().ok()?.clock.time()
        }

        pub fn current(&self) -> Option<&str> {
            self.current.as_deref()
        }

        pub fn is_open(&self) -> bool {
            #[cfg(target_os = "macos")]
            if self.system.is_some() {
                return true;
            }
            #[cfg(any(target_os = "macos", windows))]
            if self.ndi.is_some() {
                return true;
            }
            self.stream.is_some() || self.network
        }

        pub fn is_network(&self) -> bool {
            self.network
        }

        pub fn is_open_or_clips(&self) -> bool {
            self.is_open() || self.clips
        }

        /// One line for the bench: where samples come from and how many are queued.
        pub fn debug_line(&self) -> String {
            let n = self.ring.lock().map(|q| q.frames.len()).unwrap_or(0);
            format!("source={} ring={n} rate={} level={:.3}", self.current.as_deref().unwrap_or("default input"), self.sample_rate, self.analysis.level)
        }

        /// Switches analysis to audio arriving from session viewers.
        pub fn use_network(&mut self) {
            self.close();
            self.network = true;
            self.current = Some("Session viewers".into());
        }

        /// Switches analysis to the sound Phosphor itself plays (movie clips).
        pub fn use_clips(&mut self) {
            self.close();
            self.clips = true;
            self.current = Some("Clip sound".into());
        }

        pub fn is_clips(&self) -> bool {
            self.clips
        }

        /// Feeds the clip mix (stereo interleaved at `rate` Hz) into the analyzer.
        pub fn push_clips(&mut self, samples: &[f32], rate: u32) {
            if !self.clips || samples.is_empty() {
                return;
            }
            if rate > 0 && rate != self.sample_rate {
                self.sample_rate = rate;
            }
            lock(&self.ring).push(self.sample_rate, samples.chunks_exact(2).map(|lr| [lr[0], lr[1]]));
        }

        /// Feeds viewer audio (mono, 48 kHz) into the analyzer.
        pub fn push_external(&mut self, samples: &[f32]) {
            if !self.network {
                return;
            }
            lock(&self.ring).push(48_000, samples.iter().map(|v| [*v; 2]));
        }

        pub fn spectrum(&self) -> &[f32] {
            &self.spectrum
        }

        /// Fine spectrum for shaders (`FFT_BINS` values, 0..1).
        pub fn bins(&self) -> &[f32] {
            &self.bins
        }

        /// The newest `WAVE_SAMPLES` (left, right) samples in a row, as ISF hosts give them (-1..1, gain applied).
        pub fn waveform(&self) -> Vec<[f32; 2]> {
            let g = self.gain;
            self.stereo[FFT_SIZE - WAVE_SAMPLES..].iter().map(|s| s.map(|v| (v * g).clamp(-1.0, 1.0))).collect()
        }

        pub fn analysis(&self) -> AudioAnalysis {
            self.analysis
        }

        /// The newest `frames` stereo samples, interleaved (gain applied), and their sample rate: what came in during
        /// the last frame or so, for visualizers that do their own analysis (MilkDrop).
        pub fn recent(&self, frames: usize) -> (Vec<f32>, u32) {
            let g = self.gain;
            let n = frames.min(FFT_SIZE);
            (self.stereo[FFT_SIZE - n..].iter().flat_map(|s| s.map(|v| (v * g).clamp(-1.0, 1.0))).collect(), self.sample_rate)
        }

        pub fn refresh_devices(&mut self) {
            let host = cpal::default_host();
            self.devices = host.input_devices().map(|it| it.filter_map(|d| device_name(&d)).collect()).unwrap_or_default();
            #[cfg(any(target_os = "macos", windows))]
            self.devices.push(super::SYSTEM_SOUND.into());
        }

        /// Starts listening on a device (`None` = system default input).
        pub fn open(&mut self, name: Option<&str>) -> Result<(), String> {
            self.close();
            if name == Some("Session viewers") {
                self.use_network();
                return Ok(());
            }
            #[cfg(any(target_os = "macos", windows))]
            if let Some(source) = name.and_then(|n| n.strip_prefix(super::NDI_PREFIX)) {
                let feed = self.feeder();
                let rate = Arc::new(std::sync::atomic::AtomicU32::new(48_000));
                let at = rate.clone();
                let sound = crate::ndi::NdiSound::connect(source, move |frames, r| {
                    at.store(r, std::sync::atomic::Ordering::Relaxed);
                    feed(frames, r);
                })?;
                self.ndi = Some((sound, rate));
                self.sample_rate = 48_000;
                self.current = name.map(str::to_string);
                return Ok(());
            }
            #[cfg(target_os = "macos")]
            if name == Some(super::SYSTEM_SOUND) {
                let feed = self.feeder();
                self.system = Some(crate::screen_capture::SystemSound::start(move |frames| feed(frames, crate::screen_capture::SYSTEM_SOUND_RATE)));
                self.sample_rate = crate::screen_capture::SYSTEM_SOUND_RATE;
                self.current = name.map(str::to_string);
                return Ok(());
            }
            let host = cpal::default_host();
            // Windows: the default output, listened to (WASAPI records what an output plays when it's opened as an
            // input: cpal turns on loopback for it).
            let loopback = cfg!(windows) && name == Some(super::SYSTEM_SOUND);
            let device = match name {
                _ if loopback => host.default_output_device().ok_or("No sound output to listen to")?,
                Some(n) => host
                    .input_devices()
                    .map_err(|e| e.to_string())?
                    .find(|d| device_name(d).as_deref() == Some(n))
                    .ok_or_else(|| format!("Audio device '{n}' not found"))?,
                None => host.default_input_device().ok_or("No audio input device available")?,
            };
            let supported = if loopback { device.default_output_config() } else { device.default_input_config() }.map_err(|e| e.to_string())?;
            let channels = supported.channels().max(1) as usize;
            self.sample_rate = supported.sample_rate();
            let sample_rate = self.sample_rate;
            let config: cpal::StreamConfig = supported.config();
            let ring = self.ring.clone();
            let (fresh, through_on) = (self.fresh.clone(), self.through_on.clone());
            *self.ltc.lock().unwrap() = Ltc::new(self.sample_rate);
            let (ltc, ltc_on) = (self.ltc.clone(), self.ltc_on.clone());
            // Keeps the first two channels (one channel = both sides) and only the newest samples. Runs on the
            // system's sound thread: no allocations (buffers were made big enough), no panics.
            let push = move |data: &[f32]| {
                if ltc_on.load(std::sync::atomic::Ordering::Relaxed)
                    && let Ok(mut l) = ltc.lock()
                {
                    let l = &mut *l;
                    for (ch, d) in l.decoders.iter_mut().enumerate().take(channels) {
                        d.push(data.iter().skip(ch).step_by(channels).copied());
                        l.clock.update(d);
                    }
                }
                let frames = data.chunks(channels).map(|frame| [frame[0], frame.get(1).copied().unwrap_or(frame[0])]);
                if through_on.load(std::sync::atomic::Ordering::Relaxed)
                    && let Ok(mut f) = fresh.lock()
                {
                    let room = FRESH_MAX.saturating_sub(f.len());
                    f.extend(frames.clone().take(room));
                }
                lock(&ring).push(sample_rate, frames);
            };
            // Every sample format cpal has for an interface (24- and 32-bit ones are common on pro interfaces): as
            // floats, the way the analysis takes them.
            use cpal::SampleFormat as F;
            let stream = match supported.sample_format() {
                F::F32 => device.build_input_stream(config, move |d: &[f32], _| push(d), log_input_error, None),
                F::F64 => input_as::<f64>(&device, config, push),
                F::I8 => input_as::<i8>(&device, config, push),
                F::I16 => input_as::<i16>(&device, config, push),
                F::I24 => input_as::<cpal::I24>(&device, config, push),
                F::I32 => input_as::<i32>(&device, config, push),
                F::I64 => input_as::<i64>(&device, config, push),
                F::U8 => input_as::<u8>(&device, config, push),
                F::U16 => input_as::<u16>(&device, config, push),
                F::U24 => input_as::<cpal::U24>(&device, config, push),
                F::U32 => input_as::<u32>(&device, config, push),
                F::U64 => input_as::<u64>(&device, config, push),
                other => return Err(format!("Unsupported audio sample format {other:?}")),
            }
            .map_err(|e| e.to_string())?;
            stream.play().map_err(|e| e.to_string())?;
            self.stream = Some(stream);
            self.current = name.map(str::to_string);
            Ok(())
        }

        /// Hear the input on the sound output (`gain` = how loud), or stop.
        pub fn set_play_through(&mut self, on: bool, gain: f32) {
            self.through_on.store(on, std::sync::atomic::Ordering::Relaxed);
            if !on {
                self.through = None;
                lock(&self.fresh).clear();
                return;
            }
            if self.through.is_none() {
                self.through = crate::media::video::sound::PlayThrough::start();
                let mut f = lock(&self.fresh);
                let room = FRESH_MAX.saturating_sub(f.len());
                f.reserve(room);
                self.heard.reserve(FRESH_MAX);
            }
            if let Some(t) = &self.through {
                t.set_gain(gain);
            }
        }

        pub fn play_through(&self) -> bool {
            self.through.is_some()
        }

        /// Why the input isn't hearing anything, if it knows (this Mac's sound without permission).
        pub fn problem(&self) -> Option<String> {
            #[cfg(target_os = "macos")]
            if let Some(s) = &self.system {
                return s.error();
            }
            None
        }

        /// Something to analyze: a device, the session, the clips or this Mac's sound.
        fn live(&self) -> bool {
            #[cfg(target_os = "macos")]
            if self.system.is_some() {
                return true;
            }
            #[cfg(any(target_os = "macos", windows))]
            if self.ndi.is_some() {
                return true;
            }
            self.stream.is_some() || self.network || self.clips
        }

        pub fn close(&mut self) {
            self.stream = None;
            #[cfg(target_os = "macos")]
            {
                self.system = None;
            }
            #[cfg(any(target_os = "macos", windows))]
            {
                self.ndi = None;
            }
            self.network = false;
            self.clips = false;
            let mut ring = lock(&self.ring);
            ring.frames.clear();
            ring.kicks.reset(48_000);
            self.analysis = AudioAnalysis::default();
            self.spectrum.iter_mut().for_each(|v| *v = 0.0);
            self.beats.reset();
            self.last_update = None;
            self.sample_rate = 48_000;
        }

        /// Where a sound source's frames go (on its own thread): the analyzer's ring, and play-through while it's on.
        fn feeder(&self) -> impl Fn(&[[f32; 2]], u32) + Send + Sync + 'static {
            let ring = self.ring.clone();
            let (fresh, through_on) = (self.fresh.clone(), self.through_on.clone());
            move |frames, rate| {
                if through_on.load(std::sync::atomic::Ordering::Relaxed)
                    && let Ok(mut f) = fresh.lock()
                {
                    let room = FRESH_MAX.saturating_sub(f.len());
                    f.extend_from_slice(&frames[..room.min(frames.len())]);
                }
                lock(&ring).push(rate, frames.iter().copied());
            }
        }

        /// Analyzes the newest samples; call once per frame.
        pub fn update(&mut self) -> AudioAnalysis {
            if !self.live() {
                return AudioAnalysis::default();
            }
            // Play-through: what came in since the last frame goes to the sound output.
            if let Some(t) = &self.through {
                // Swap buffers (both keep their size), so the sound thread never has to grow an emptied one.
                std::mem::swap(&mut *lock(&self.fresh), &mut self.heard);
                t.push(&self.heard, self.sample_rate);
                self.heard.clear();
            }
            #[cfg(any(target_os = "macos", windows))]
            if let Some(rate) = self.ndi.as_ref().map(|(_, r)| r.load(std::sync::atomic::Ordering::Relaxed)).filter(|r| *r > 0 && *r != self.sample_rate) {
                self.sample_rate = rate;
            }
            let now = web_time::Instant::now();
            let dt = self.last_update.map_or(1.0 / 60.0, |t| (now - t).as_secs_f32()).clamp(0.001, 0.1);
            self.last_update = Some(now);
            let (kick_dt, kick_tail, discontinuity) = {
                let mut input = lock(&self.ring);
                if input.frames.len() < FFT_SIZE {
                    self.analysis.beat = false;
                    return self.analysis;
                }
                let q = &input.frames;
                let start = q.len() - FFT_SIZE;
                for i in 0..FFT_SIZE {
                    let s = q[start + i];
                    self.stereo[i] = s;
                    self.raw[i] = (s[0] + s[1]) * 0.5;
                }
                let kicks = &mut input.kicks;
                std::mem::swap(&mut self.kick_levels, &mut kicks.levels);
                (kicks.hop as f32 / kicks.rate as f32, kicks.count as f32 / kicks.rate as f32, std::mem::take(&mut kicks.discontinuity))
            };
            let rms = (self.raw.iter().map(|v| v * v).sum::<f32>() / FFT_SIZE as f32).sqrt();
            for (i, c) in self.scratch.iter_mut().enumerate() {
                *c = Complex::new(self.raw[i] * self.window[i], 0.0);
            }
            self.fft.process(&mut self.scratch);

            // Windowed magnitude ≈ amplitude · N/4, so this maps a full-scale sine to 1.0.
            let scale = 4.0 / FFT_SIZE as f32;
            let bin_hz = self.sample_rate as f32 / FFT_SIZE as f32;
            let band = |lo: f32, hi: f32| -> f32 {
                let a = ((lo / bin_hz) as usize).clamp(1, FFT_SIZE / 2 - 1);
                let b = ((hi / bin_hz) as usize).clamp(a + 1, FFT_SIZE / 2);
                self.scratch[a..b].iter().map(|c| c.norm()).sum::<f32>() / (b - a) as f32 * scale
            };
            let gain = self.gain * 6.0;
            let shape = |v: f32| (v * gain).max(0.0).sqrt().min(1.0);
            let targets = [shape(rms * 1.414), shape(band(20.0, 250.0)), shape(band(250.0, 2000.0)), shape(band(2000.0, 8000.0))];
            let bars: Vec<f32> = (0..SPECTRUM_BARS)
                .map(|i| {
                    let f = |k: usize| 30.0 * (16_000.0f32 / 30.0).powf(k as f32 / SPECTRUM_BARS as f32);
                    shape(band(f(i), f(i + 1)))
                })
                .collect();

            for i in 0..FFT_BINS {
                let f = |k: usize| 30.0 * (16_000.0f32 / 30.0).powf(k as f32 / FFT_BINS as f32);
                self.bins[i] = shape(band(f(i), f(i + 1)));
            }
            let env = self.envelope;
            let follow = |s: &mut f32, v: f32| env.follow(s, v, dt);
            follow(&mut self.analysis.level, targets[0]);
            follow(&mut self.analysis.low, targets[1]);
            follow(&mut self.analysis.mid, targets[2]);
            follow(&mut self.analysis.high, targets[3]);
            for (s, v) in self.spectrum.iter_mut().zip(bars) {
                follow(s, v);
            }
            if discontinuity {
                self.beats.reset();
            }
            let hops = self.kick_levels.len();
            let mut hit = false;
            for (i, power) in self.kick_levels.drain(..).enumerate() {
                if self.beats.process(power, kick_dt) {
                    hit = true;
                    self.analysis.beat_age = (hops - 1 - i) as f32 * kick_dt + kick_tail;
                    self.analysis.beat_strength = power.sqrt();
                }
            }
            self.beats.fill(&mut self.analysis, hit);
            self.analysis
        }
    }

    #[cfg(test)]
    mod ring_tests {
        use super::*;

        fn measure_kicks(rate: u32, bpm: u32, buffers_ms: &[usize], pickups: bool) -> AudioAnalysis {
            let mut input = AudioInput::new();
            input.use_clips();
            let period = rate as usize * 60 / bpm as usize;
            let end = 16 * rate as usize;
            let mut head = 0;
            let mut analysis = AudioAnalysis::default();
            for gap_ms in buffers_ms.iter().cycle() {
                let tail = (head + gap_ms * rate as usize / 1000).min(end);
                let samples: Vec<_> = (head..tail).flat_map(|i| {
                    let phase = i % period;
                    let pickup = pickups && (i / period).is_multiple_of(4) && phase >= period / 2;
                    let age = (phase - if pickup { period / 2 } else { 0 }) as f32 / rate as f32;
                    let kick = if age < 0.075 {
                        (-40.0 * age).exp() * if pickup { 0.65 } else { 1.0 }
                    } else {
                        0.0
                    };
                    let time = i as f32 / rate as f32;
                    let sample = 0.3 * kick * (TAU * 58.0 * time).sin() + 0.02 * (TAU * 1000.0 * time).sin();
                    [sample, sample]
                }).collect();
                input.push_clips(&samples, rate);
                analysis = input.update();
                head = tail;
                if head == end {
                    break;
                }
            }
            analysis
        }

        #[test]
        fn tempo_uses_samples_even_when_the_interface_stalls() {
            for (rate, expected) in [(48_000, 120), (44_100, 180)] {
                let smooth = measure_kicks(rate, expected, &[16, 17], false);
                let stalled = measure_kicks(rate, expected, &[430, 16, 510, 93], false);
                assert!((stalled.bpm - expected as f32).abs() < 2.0, "{stalled:?}");
                assert!((smooth.bpm - stalled.bpm).abs() < 0.5, "{smooth:?} vs {stalled:?}");
                assert!(stalled.confidence > 0.8, "{stalled:?}");
            }
        }

        /// A bar of music in the kick band: `(beat position, level)` hits repeated every 4 beats at `bpm`, fed in
        /// 17 ms buffers for `secs` seconds.
        fn measure_pattern(bpm: f32, hits: &[(f32, f32)], secs: usize) -> AudioAnalysis {
            let rate = 48_000usize;
            let mut input = AudioInput::new();
            input.use_clips();
            let beat = 60.0 / bpm;
            let end = secs * rate;
            let mut analysis = AudioAnalysis::default();
            let mut head = 0;
            while head < end {
                let tail = (head + rate * 17 / 1000).min(end);
                let samples: Vec<_> = (head..tail).flat_map(|i| {
                    let time = i as f32 / rate as f32;
                    let in_bar = time % (4.0 * beat);
                    let mut sample = 0.01 * (TAU * 3000.0 * time).sin();
                    for &(at, level) in hits {
                        let age = in_bar - at * beat;
                        if (0.0..0.12).contains(&age) {
                            sample += 0.3 * level * (-30.0 * age).exp() * (TAU * 55.0 * time).sin();
                        }
                    }
                    [sample, sample]
                }).collect();
                input.push_clips(&samples, rate as u32);
                analysis = input.update();
                head = tail;
            }
            analysis
        }

        /// Bass notes between the kicks are not beats: slower music with an off-beat bass line used to read
        /// nearly twice its tempo.
        #[test]
        fn a_bass_line_between_kicks_does_not_double_the_tempo() {
            let four = |bass: &[(f32, f32)]| -> Vec<(f32, f32)> { (0..4).map(|b| (b as f32, 1.0)).chain(bass.iter().copied()).collect() };
            let offbeats = four(&[(0.5, 0.8), (1.5, 0.8), (2.5, 0.8), (3.5, 0.8)]);
            let syncopated = four(&[(0.75, 0.7), (1.5, 0.6), (2.75, 0.7), (3.5, 0.6)]);
            let hiphop = vec![(0.0, 1.0), (1.5, 0.8), (2.0, 1.0), (2.75, 0.7), (1.0, 0.5), (3.0, 0.5)];
            let rock = vec![(0.0, 1.0), (1.0, 0.5), (2.0, 1.0), (3.0, 0.5)];
            for (name, bpm, pattern) in [
                ("off-beat bass", 96.0, &offbeats),
                ("off-beat bass", 105.0, &offbeats),
                ("syncopated bass", 124.0, &syncopated),
                ("syncopated bass", 100.0, &syncopated),
                ("hip-hop", 90.0, &hiphop),
                ("kick on 1 and 3, softer 2 and 4", 120.0, &rock),
                ("kick on 1 and 3, softer 2 and 4", 140.0, &rock),
                ("four on the floor", 128.0, &four(&[])),
                ("four on the floor", 172.0, &four(&[])),
                ("four on the floor", 75.0, &four(&[])),
            ] {
                let analysis = measure_pattern(bpm, pattern, 16);
                assert!((analysis.bpm - bpm).abs() < 1.0 && analysis.confidence > 0.5, "{name} at {bpm}: read {:.1} ({analysis:?})", analysis.bpm);
            }
        }

        #[test]
        fn occasional_bass_pickups_do_not_double_the_tempo() {
            let analysis = measure_kicks(48_000, 100, &[480, 17, 26], true);
            assert!((analysis.bpm - 100.0).abs() < 2.0, "{analysis:?}");
            assert!(analysis.confidence >= 0.6, "{analysis:?}");
        }

        /// The ring keeps only the newest `RING_LEN` samples and never grows past the size it was made with (the
        /// sound thread pushes into it: growing would allocate there), even for a block bigger than the ring.
        #[test]
        fn the_ring_keeps_the_newest_without_growing() {
            let mut q = VecDeque::with_capacity(RING_LEN);
            let cap = q.capacity();
            for block in 0..10 {
                push_newest(&mut q, (0..RING_LEN / 3 + 7).map(|i| [(block * 10_000 + i) as f32; 2]));
            }
            push_newest(&mut q, (0..RING_LEN * 3).map(|i| [i as f32, -(i as f32)]));
            assert_eq!(q.len(), RING_LEN);
            assert_eq!(q.capacity(), cap, "no new memory");
            assert_eq!(q.back(), Some(&[(RING_LEN * 3 - 1) as f32, -((RING_LEN * 3 - 1) as f32)]), "newest last");
            assert_eq!(q.front(), Some(&[(RING_LEN * 2) as f32, -((RING_LEN * 2) as f32)]), "oldest dropped");
        }

        /// Play-through waits at most `FRESH_MAX` samples and the buffers keep their memory between frames.
        #[test]
        fn play_through_buffer_is_bounded_and_kept() {
            let mut input = AudioInput::new();
            input.through_on.store(true, std::sync::atomic::Ordering::Relaxed);
            lock(&input.fresh).reserve(FRESH_MAX);
            input.heard.reserve(FRESH_MAX);
            let feed = input.feeder();
            let block = vec![[0.25f32; 2]; 4096];
            for _ in 0..(FRESH_MAX / 4096 + 5) {
                feed(&block, 48_000);
            }
            assert_eq!(lock(&input.fresh).len(), FRESH_MAX, "a stalled frame can't grow it");
            std::mem::swap(&mut *lock(&input.fresh), &mut input.heard);
            input.heard.clear();
            assert!(lock(&input.fresh).capacity() >= FRESH_MAX && input.heard.capacity() >= FRESH_MAX);
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod stub {
    use super::AudioAnalysis;

    /// Browser audio input arrives with the WebRTC work; until then the panel shows silence.
    pub struct AudioInput {
        pub gain: f32,
        pub envelope: super::Envelope,
        pub beats: super::BeatTracker,
    }

    impl AudioInput {
        pub fn new() -> Self {
            Self { gain: 1.0, envelope: Default::default(), beats: Default::default() }
        }
        pub fn devices(&self) -> &[String] {
            &[]
        }
        pub fn current(&self) -> Option<&str> {
            None
        }
        pub fn is_open(&self) -> bool {
            false
        }
        pub fn spectrum(&self) -> &[f32] {
            &[]
        }
        pub fn set_play_through(&mut self, _on: bool, _gain: f32) {}
        pub fn play_through(&self) -> bool {
            false
        }
        pub fn problem(&self) -> Option<String> {
            None
        }
        pub fn bins(&self) -> &[f32] {
            &[]
        }
        pub fn waveform(&self) -> Vec<[f32; 2]> {
            Vec::new()
        }
        pub fn analysis(&self) -> AudioAnalysis {
            AudioAnalysis::default()
        }
        pub fn refresh_devices(&mut self) {}
        pub fn open(&mut self, _name: Option<&str>) -> Result<(), String> {
            Err("Audio input in the browser is coming with network sessions".into())
        }
        pub fn close(&mut self) {}
        pub fn is_open_or_clips(&self) -> bool {
            false
        }

        pub fn is_clips(&self) -> bool {
            false
        }
        pub fn debug_line(&self) -> String {
            String::new()
        }
        pub fn use_clips(&mut self) {}
        pub fn push_clips(&mut self, _samples: &[f32], _rate: u32) {}
        pub fn is_network(&self) -> bool {
            false
        }
        pub fn use_network(&mut self) {}
        pub fn set_ltc(&self, _on: bool) {}
        pub fn ltc_time(&self) -> Option<f64> {
            None
        }
        pub fn push_external(&mut self, _samples: &[f32]) {}
        pub fn update(&mut self) -> AudioAnalysis {
            AudioAnalysis::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BeatTracker;

    #[test]
    fn a_band_reads_only_its_frequencies() {
        // Loud only in the bottom quarter of the bins (30 Hz to about 140 Hz).
        let bins: Vec<f32> = (0..256).map(|i| if i < 64 { 1.0 } else { 0.0 }).collect();
        assert!(super::band_level(&bins, 40.0, 100.0) > 0.99, "a kick band");
        assert!(super::band_level(&bins, 2000.0, 6000.0) < 0.01, "hats");
        assert_eq!(super::band_level(&[], 40.0, 100.0), 0.0);
        assert!(super::band_level(&bins, 100.0, 40.0) > 0.99, "either way round");
    }

    /// A kick every 0.5 s (120 BPM) at 60 fps should be found and timed.
    #[test]
    fn detects_120_bpm() {
        let mut t = BeatTracker::default();
        let dt = 1.0 / 60.0;
        let mut hits = 0;
        let mut a = super::AudioAnalysis::default();
        for f in 0..(60 * 12) {
            let time = f as f32 * dt;
            let phase = (time % 0.5) / 0.5;
            // Sharp attack, quick decay, with a bit of background.
            let energy = 0.02 + if phase < 0.12 { 1.0 - phase / 0.12 } else { 0.0 };
            let hit = t.process(energy, dt);
            t.fill(&mut a, hit);
            hits += hit as i32;
        }
        assert!((22..=26).contains(&hits), "hits {hits}");
        assert!((a.bpm - 120.0).abs() < 3.0, "bpm {}", a.bpm);
        assert!(a.confidence > 0.8, "confidence {}", a.confidence);
    }
}

#[cfg(test)]
mod envelope_tests {
    use super::Envelope;

    #[test]
    fn attack_and_release_shape_the_signal() {
        let mut s = 0.0;
        Envelope::default().follow(&mut s, 1.0, 0.016);
        assert_eq!(s, 1.0, "no attack: instant");
        let slow = Envelope { attack: 0.2, release: 0.5 };
        let mut s = 0.0;
        slow.follow(&mut s, 1.0, 0.2);
        assert!((s - 0.632).abs() < 0.01, "one attack time reaches ~63%: {s}");
        slow.follow(&mut s, 0.0, 0.5);
        assert!((s - 0.632 * 0.368).abs() < 0.01, "one release time falls to ~37%: {s}");
    }
}
