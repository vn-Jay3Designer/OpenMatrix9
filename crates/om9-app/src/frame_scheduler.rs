// SPDX-License-Identifier: LGPL-2.1-or-later
//! One nonblocking window clock. Input wakes the UI independently of heavy scene draws.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Keep remote compositor/VSync waits out of the CAD frame clock. AutoNoVsync
/// selects a supported nonblocking mode (and retains wgpu's supported fallback).
/// Local sessions keep VSync; the override is for same-binary pacing diagnostics.
pub fn surface_present_mode(remote_session: bool, diagnostic_override: Option<&str>) -> eframe::wgpu::PresentMode {
    let avoid_vsync = match diagnostic_override {
        Some("auto-vsync") => false,
        Some("auto-no-vsync") => true,
        _ => remote_session,
    };
    if avoid_vsync { eframe::wgpu::PresentMode::AutoNoVsync }
    else { eframe::wgpu::PresentMode::AutoVsync }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PreviewQuality {
    #[default]
    Q0,
    Q1,
    Q2,
    Q3,
}
impl PreviewQuality {
    pub fn scale(self) -> f32 {
        match self {
            Self::Q0 => 1.,
            Self::Q1 => 0.85,
            Self::Q2 => 0.7,
            Self::Q3 => 0.5,
        }
    }
    pub fn samples(self) -> u32 {
        match self {
            Self::Q0 | Self::Q1 => 4,
            _ => 1,
        }
    }
    pub fn pixels(self) -> f64 {
        match self {
            Self::Q0 => 0.5,
            Self::Q1 => 1.,
            Self::Q2 => 2.,
            Self::Q3 => 4.,
        }
    }
    pub fn index(self) -> u8 {
        match self {
            Self::Q0 => 0,
            Self::Q1 => 1,
            Self::Q2 => 2,
            Self::Q3 => 3,
        }
    }
}
/// Local navigation cadence. The renderer keeps one scene frame in flight, so a scene slower than
/// this simply runs at its own pace; waiting for a coarser clock would only delay it further.
const LOCAL_HZ: u32 = 60;
/// Remote Desktop encodes about 30 frames per second, with 24 as the fallback under load.
const REMOTE_HZ: u32 = 30;

pub struct WindowFrameScheduler {
    hz: u32,
    fixed: bool,
    pub quality: PreviewQuality,
    next: Option<Instant>,
    last: Option<Instant>,
    pub interval: Option<Duration>,
    history: VecDeque<(Instant, f64, bool)>,
    switched: Instant,
    recovery: Option<Instant>,
}
impl WindowFrameScheduler {
    pub fn from_env() -> Self {
        let hz = std::env::var("OM9_FRAME_HZ")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite());
        Self::for_session(hz, om9_native_owner::remote_desktop_session(), Instant::now())
    }
    pub fn new(fixed: Option<f64>, now: Instant) -> Self {
        Self::for_session(fixed, false, now)
    }
    pub fn for_session(fixed: Option<f64>, remote_session: bool, now: Instant) -> Self {
        let fixed = fixed.filter(|v| *v == 24. || *v == 30. || *v == 60.);
        let default = if remote_session { REMOTE_HZ } else { LOCAL_HZ };
        Self {
            hz: fixed.map_or(default, |v| v as u32),
            fixed: fixed.is_some(),
            quality: PreviewQuality::Q0,
            next: None,
            last: None,
            interval: None,
            history: VecDeque::new(),
            switched: now,
            recovery: None,
        }
    }
    pub fn hz(&self) -> u32 {
        self.hz
    }
    pub fn target(&self) -> Duration {
        Duration::from_secs_f64(1. / self.hz as f64)
    }
    pub fn due(&self, now: Instant) -> bool {
        // Winit/vsync may deliver the frame a fraction early. Refusing that opportunity would
        // present the cached image and postpone a ready camera by an entire refresh interval.
        // This is CPU dispatch lead, never future camera sampling; the absolute cadence stays fixed.
        // At 60 Hz the lead reaches the closest refresh before the deadline, so 75, 90 and 144 Hz
        // monitors get evenly spaced frames instead of alternating short and long ones.
        let lead = Duration::from_millis(if self.hz == LOCAL_HZ { 6 } else { 1 });
        self.next.is_none_or(|n| n.saturating_duration_since(now) <= lead)
    }
    /// Called once per rendered window frame, never from a pane or a layout retry.
    pub fn begin(&mut self, now: Instant) {
        self.interval = self.last.map(|last| now.saturating_duration_since(last));
        self.last = Some(now);
        let period = self.target();
        let from = if self.hz == LOCAL_HZ { now } else { self.next.unwrap_or(now) };
        let mut next = from + period;
        if next <= now {
            next = now + period;
        }
        self.next = Some(next);
    }
    pub fn idle(&mut self) {
        self.last = None;
        self.next = None;
        self.interval = None;
        self.recovery = None;
        self.history.clear();
    }
    pub fn reset_quality_feedback(&mut self) {
        self.recovery = None;
        self.history.clear();
    }
    pub fn wait(&self, now: Instant) -> Duration {
        self.next.map_or(Duration::ZERO, |n| {
            n.saturating_duration_since(now)
                .saturating_sub(Duration::from_millis(1))
        })
    }
    pub fn observe(&mut self, now: Instant, work: Duration) {
        let late = self
            .interval
            .is_some_and(|dt| dt > self.target() + Duration::from_millis(2));
        self.observe_load(now, work, late);
    }
    pub fn observe_load(&mut self, now: Instant, work: Duration, missed: bool) {
        let ms = work.as_secs_f64() * 1000.;
        let budget = self.target().as_secs_f64() * 1000.;
        let late = missed || ms > budget;
        self.history.push_back((now, ms, late));
        while self
            .history
            .front()
            .is_some_and(|(t, _, _)| now.saturating_duration_since(*t) > Duration::from_secs(1))
        {
            self.history.pop_front();
        }
        if self.fixed || self.hz == LOCAL_HZ {
            return;
        }
        let can_switch = now.saturating_duration_since(self.switched) >= Duration::from_secs(5);
        let full_window = self.history.front().is_some_and(|(t, _, _)| {
            now.saturating_duration_since(*t) >= Duration::from_millis(900)
        });
        if self.hz == 30
            && full_window
            && self.history.iter().filter(|r| r.2).count() * 5 > self.history.len()
            && can_switch
        {
            self.hz = 24;
            self.switched = now;
            self.recovery = None;
        }
        if self.hz == 24 {
            let mut work: Vec<_> = self.history.iter().map(|r| r.1).collect();
            work.sort_by(f64::total_cmp);
            let fast =
                !work.is_empty() && work[((work.len() - 1) as f64 * 0.95).ceil() as usize] <= 25.;
            if !fast {
                self.recovery = None;
            } else {
                let start = *self.recovery.get_or_insert(now);
                if now.saturating_duration_since(start) >= Duration::from_secs(3) && can_switch {
                    self.hz = 30;
                    self.switched = now;
                    self.recovery = None;
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadlines_do_not_sleep_or_inherit_idle() {
        let now = Instant::now();
        let mut s = WindowFrameScheduler::new(Some(30.), now);
        s.begin(now);
        assert!(!s.due(now));
        assert!(s.due(now + Duration::from_secs(1)));
        s.begin(now + Duration::from_secs(1));
        assert!(s.wait(now + Duration::from_secs(1)) <= s.target());
        s.idle();
        s.begin(now + Duration::from_secs(20));
        assert!(s.interval.is_none());
    }
    #[test]
    fn sustained_load_preserves_full_resolution_and_antialiasing() {
        let now = Instant::now();
        let mut s = WindowFrameScheduler::new(None, now);
        for i in 0..200 {
            s.observe(
                now + Duration::from_millis(i * 40),
                Duration::from_millis(50),
            );
            assert_eq!(s.quality.scale(), 1.0);
            assert_eq!(s.quality.samples(), 4);
        }
        assert_eq!(s.hz(), 60, "a heavy scene keeps the local cadence");
    }
    #[test]
    fn invalid_hz_never_panics() {
        let s = WindowFrameScheduler::new(Some(f64::NAN), Instant::now());
        assert_eq!(s.hz(), 60);
        assert_eq!(WindowFrameScheduler::new(Some(45.), Instant::now()).hz(), 60);
        for hz in [24, 30, 60] {
            assert_eq!(WindowFrameScheduler::new(Some(f64::from(hz)), Instant::now()).hz(), hz);
        }
    }
    #[test]
    fn auto_fallback_and_recovery_require_sustained_windows() {
        let now = Instant::now();
        let mut s = WindowFrameScheduler::for_session(None, true, now);
        assert_eq!(s.hz(), 30, "Remote Desktop keeps its cadence");
        for i in 0..=360 {
            s.observe_load(
                now + Duration::from_millis(i * 34),
                Duration::from_millis(40),
                true,
            );
        }
        assert_eq!(s.hz(), 24);
        for i in 1..=180 {
            s.observe_load(
                now + Duration::from_millis(12240 + i * 42),
                Duration::from_millis(5),
                false,
            );
        }
        assert_eq!(s.hz(), 30);
        s.idle();
        assert!(s.recovery.is_none());
        assert!(s.history.is_empty());
    }
    /// Replays `count` frames of constant work on a monitor and returns the frame intervals in ms.
    fn replay(s: &mut WindowFrameScheduler, monitor_hz: f64, work_ms: f64, count: usize) -> Vec<f64> {
        let mut now = Instant::now();
        let refresh = Duration::from_secs_f64(1. / monitor_hz);
        let busy = refresh * (work_ms / 1000. * monitor_hz).ceil().max(1.) as u32;
        let mut out = Vec::new();
        while out.len() < count {
            if s.due(now) {
                s.begin(now);
                out.extend(s.interval.map(|d| d.as_secs_f64() * 1000.));
                now += busy;
            } else {
                now += refresh;
            }
        }
        out
    }
    #[test]
    fn light_scene_is_even_on_common_monitors() {
        for (monitor, wanted) in [(59.94, 16.68), (60., 16.67), (60.3, 16.58), (75., 13.33), (90., 11.11),
            (100., 20.), (120., 16.67), (144., 13.89), (165., 12.12), (240., 12.5)] {
            let mut s = WindowFrameScheduler::new(None, Instant::now());
            for dt in replay(&mut s, monitor, 5., 600) {
                assert!((dt - wanted).abs() < 0.05, "{monitor} Hz monitor: {dt} ms");
            }
        }
    }
    #[test]
    fn heavy_scene_never_waits_longer_than_on_the_30_hz_clock() {
        for monitor in [60., 75., 120., 144.] {
            for work in [12., 18., 25., 30., 40., 70.] {
                let now = Instant::now();
                let new = replay(&mut WindowFrameScheduler::new(None, now), monitor, work, 200);
                let old = replay(&mut WindowFrameScheduler::new(Some(30.), now), monitor, work, 200);
                let max = |v: &[f64]| v.iter().copied().fold(0., f64::max);
                assert!(new.iter().sum::<f64>() <= old.iter().sum::<f64>() + 0.01);
                assert!(max(&new) <= max(&old) + 0.01, "{monitor} Hz monitor, {work} ms work");
            }
        }
    }
}
