//! Deterministic watchdog. Missing telemetry is unknown, never a healthy sample.
use crate::StudioResult;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WatchdogThresholds {
    pub startup_grace: f64,
    pub program_silent_s: f64,
    pub picture_black_s: f64,
    pub picture_stopped_s: f64,
    pub render_stopped_s: f64,
    pub bitrate_floor_s: f64,
    pub bitrate_floor_kbps: f64,
    pub av_drift_ms: f64,
    pub takeover_long_s: f64,
}
impl Default for WatchdogThresholds {
    fn default() -> Self {
        Self {
            startup_grace: 5.,
            program_silent_s: 3.,
            picture_black_s: 3.,
            picture_stopped_s: 5.,
            render_stopped_s: 3.,
            bitrate_floor_s: 5.,
            bitrate_floor_kbps: 1000.,
            av_drift_ms: 300.,
            takeover_long_s: 300.,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WatchdogSignals {
    pub session_id: String,
    pub now_s: f64,
    pub session_elapsed_s: f64,
    pub recording: bool,
    pub streaming: bool,
    pub mic_muted: Option<bool>,
    pub master_db: Option<f64>,
    /// Normalized mean luma, 0..1.
    pub mean_luma: Option<f64>,
    pub picture_frozen: Option<bool>,
    pub render_stalled: Option<bool>,
    pub destination_unhealthy: Option<bool>,
    pub bitrate_kbps: Option<f64>,
    pub av_skew_ms: Option<f64>,
    pub screen_hidden: bool,
    pub takeover_active: bool,
    pub dark_takeover: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Alert {
    pub id: String,
    pub status: String,
    pub severity: String,
    pub message: String,
    pub fix_kind: Option<String>,
    pub since_s: f64,
    pub snoozed_until_s: Option<f64>,
    pub snoozed_session: bool,
    pub signal_available: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Snooze {
    until_s: Option<f64>,
    session: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Watchdog {
    pub thresholds: WatchdogThresholds,
    pub alerts: BTreeMap<String, Alert>,
    since: BTreeMap<String, f64>,
    session_id: String,
    last_now_s: f64,
    #[serde(default)]
    snoozes: BTreeMap<String, Snooze>,
}
impl Watchdog {
    pub fn eval(&mut self, s: &WatchdogSignals) -> StudioResult<Vec<Alert>> {
        let t = &self.thresholds;
        if [
            s.now_s,
            s.session_elapsed_s,
            t.startup_grace,
            t.program_silent_s,
            t.picture_black_s,
            t.picture_stopped_s,
            t.render_stopped_s,
            t.bitrate_floor_s,
            t.bitrate_floor_kbps,
            t.av_drift_ms,
            t.takeover_long_s,
        ]
        .iter()
        .any(|v| !v.is_finite() || *v < 0.)
            || [s.master_db, s.mean_luma, s.bitrate_kbps, s.av_skew_ms]
                .into_iter()
                .flatten()
                .any(|v| !v.is_finite())
            || s.mean_luma.is_some_and(|v| !(0. ..=1.).contains(&v))
        {
            return Err("Watchdog requires finite valid telemetry and thresholds".into());
        }
        if s.session_id != self.session_id {
            self.alerts.clear();
            self.since.clear();
            self.snoozes.clear();
            self.session_id.clone_from(&s.session_id);
            self.last_now_s = s.now_s;
        }
        if s.now_s < self.last_now_s {
            return Err("Watchdog clock must be monotonic within a session".into());
        }
        self.last_now_s = s.now_s;
        self.snoozes.retain(|_, snooze| {
            snooze.session || snooze.until_s.is_some_and(|until| until > s.now_s)
        });
        let active = (s.recording || s.streaming) && s.session_elapsed_s >= t.startup_grace;
        let checks = [
            (
                "mic_muted",
                s.mic_muted,
                0.,
                "critical",
                "Your active microphone is muted.",
                Some("unmute_mic"),
            ),
            (
                "program_silent",
                s.master_db.map(|v| v < -60.),
                t.program_silent_s,
                "critical",
                "The program mix is silent.",
                Some("unmute_mic"),
            ),
            (
                "picture_black",
                if s.screen_hidden || s.dark_takeover {
                    Some(false)
                } else {
                    s.mean_luma.map(|v| v < 16. / 255.)
                },
                t.picture_black_s,
                "critical",
                "The program picture is black.",
                Some("retry_capture"),
            ),
            (
                "picture_stopped",
                if s.screen_hidden || s.takeover_active {
                    Some(false)
                } else {
                    s.picture_frozen
                },
                t.picture_stopped_s,
                "warn",
                "The program picture has stopped changing.",
                Some("retry_capture"),
            ),
            (
                "render_stopped",
                s.render_stalled,
                t.render_stopped_s,
                "critical",
                "The compositor is no longer rendering frames.",
                Some("retry_capture"),
            ),
            (
                "destination_down",
                if s.streaming {
                    s.destination_unhealthy
                } else {
                    Some(false)
                },
                0.,
                "critical",
                "A live destination is unhealthy.",
                Some("reconnect_destination"),
            ),
            (
                "bitrate_floor",
                if s.streaming {
                    s.bitrate_kbps.map(|v| v < t.bitrate_floor_kbps)
                } else {
                    Some(false)
                },
                t.bitrate_floor_s,
                "warn",
                "Streaming bitrate is below the configured floor.",
                Some("reconnect_destination"),
            ),
            (
                "av_drift",
                s.av_skew_ms.map(|v| v.abs() > t.av_drift_ms),
                0.,
                "warn",
                "Audio and picture are more than the allowed time apart.",
                None,
            ),
            (
                "takeover_long",
                Some(s.screen_hidden || s.takeover_active),
                t.takeover_long_s,
                "warn",
                "A privacy screen or takeover is still on.",
                Some(if s.screen_hidden {
                    "show_screen"
                } else {
                    "clear_takeover"
                }),
            ),
        ];
        for (id, failing, delay, severity, message, fix) in checks {
            if !active || failing == Some(false) {
                self.since.remove(id);
                self.alerts.remove(id);
                continue;
            }
            if let Some(alert) = self.alerts.get_mut(id) {
                alert.signal_available = failing.is_some();
            }
            if failing.is_none() {
                self.since.remove(id);
                continue;
            }
            let since = *self.since.entry(id.into()).or_insert(s.now_s);
            if s.now_s - since < delay {
                continue;
            }
            let alert = self.alerts.entry(id.into()).or_insert_with(|| Alert {
                id: id.into(),
                status: "active".into(),
                severity: severity.into(),
                message: message.into(),
                fix_kind: fix.map(str::to_owned),
                since_s: since,
                snoozed_until_s: None,
                snoozed_session: false,
                signal_available: true,
            });
            alert.fix_kind = fix.map(str::to_owned);
        }
        for (id, alert) in &mut self.alerts {
            if let Some(snooze) = self.snoozes.get(id) {
                alert.status = "snoozed".into();
                alert.snoozed_session = snooze.session;
                alert.snoozed_until_s = snooze.until_s;
            } else if alert.status == "snoozed" {
                alert.status = "active".into();
                alert.snoozed_until_s = None;
                alert.snoozed_session = false;
            }
        }
        Ok(self.alerts.values().cloned().collect())
    }
    pub fn handle(&mut self, id: &str, action: &str) -> StudioResult<Alert> {
        let alert = self.alerts.get_mut(id).ok_or("Alert is no longer active")?;
        match action {
            "ack" => {
                self.snoozes.remove(id);
                alert.status = "acked".into();
                alert.snoozed_session = false;
                alert.snoozed_until_s = None;
            }
            "snooze_10m" => {
                self.snoozes.insert(
                    id.into(),
                    Snooze {
                        until_s: Some(self.last_now_s + 600.),
                        session: false,
                    },
                );
                alert.status = "snoozed".into();
                alert.snoozed_until_s = Some(self.last_now_s + 600.);
                alert.snoozed_session = false;
            }
            "snooze_session" => {
                self.snoozes.insert(
                    id.into(),
                    Snooze {
                        until_s: None,
                        session: true,
                    },
                );
                alert.status = "snoozed".into();
                alert.snoozed_session = true;
                alert.snoozed_until_s = None;
            }
            "fix" if alert.fix_kind.is_some() => {}
            _ => return Err("Unknown alert action or no automatic fix available".into()),
        }
        Ok(alert.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(now: f64) -> WatchdogSignals {
        WatchdogSignals {
            session_id: "take1".into(),
            now_s: now,
            session_elapsed_s: now,
            recording: true,
            streaming: true,
            mic_muted: Some(true),
            master_db: Some(-80.),
            mean_luma: Some(0.),
            picture_frozen: Some(true),
            render_stalled: Some(true),
            destination_unhealthy: Some(true),
            bitrate_kbps: Some(100.),
            av_skew_ms: Some(301.),
            ..Default::default()
        }
    }
    #[test]
    fn grace_sustained_conditions_and_recovery() {
        let mut w = Watchdog::default();
        assert!(w.eval(&sample(4.)).unwrap().is_empty());
        assert_eq!(w.eval(&sample(5.)).unwrap().len(), 3);
        assert_eq!(w.eval(&sample(11.)).unwrap().len(), 8);
        w.eval(&WatchdogSignals {
            now_s: 12.,
            ..Default::default()
        })
        .unwrap();
        assert!(w.alerts.is_empty());
    }
    #[test]
    fn ack_snooze_expiry_session_reset_and_dark_suppression() {
        let mut w = Watchdog::default();
        w.eval(&sample(5.)).unwrap();
        w.handle("mic_muted", "ack").unwrap();
        w.eval(&sample(6.)).unwrap();
        assert_eq!(w.alerts["mic_muted"].status, "acked");
        w.handle("mic_muted", "snooze_10m").unwrap();
        w.eval(&sample(605.)).unwrap();
        assert_eq!(w.alerts["mic_muted"].status, "snoozed");
        w.eval(&sample(606.)).unwrap();
        assert_eq!(w.alerts["mic_muted"].status, "active");
        w.handle("mic_muted", "snooze_session").unwrap();
        let mut s = sample(1000.);
        s.screen_hidden = true;
        w.eval(&s).unwrap();
        assert!(!w.alerts.contains_key("picture_black"));
        assert_eq!(w.alerts["mic_muted"].status, "snoozed");
        s.session_id = "take2".into();
        w.eval(&s).unwrap();
        assert_eq!(w.alerts["mic_muted"].status, "active");
        assert!(w.eval(&sample(f64::NAN)).is_err());
    }
    #[test]
    fn takeover_timer_suppression_and_unknown_telemetry() {
        let mut w = Watchdog::default();
        let mut s = WatchdogSignals {
            session_id: "privacy".into(),
            recording: true,
            now_s: 5.,
            session_elapsed_s: 5.,
            screen_hidden: true,
            mean_luma: Some(0.),
            ..Default::default()
        };
        w.eval(&s).unwrap();
        s.now_s = 304.;
        s.session_elapsed_s = 304.;
        assert!(w.eval(&s).unwrap().is_empty());
        s.now_s = 305.;
        s.session_elapsed_s = 305.;
        assert_eq!(
            w.eval(&s).unwrap()[0].fix_kind.as_deref(),
            Some("show_screen")
        );
        s.now_s = 306.;
        s.screen_hidden = false;
        s.mean_luma = None;
        assert!(w.eval(&s).unwrap().is_empty());
        s.now_s = 307.;
        s.takeover_active = true;
        s.dark_takeover = true;
        s.mean_luma = Some(0.);
        w.eval(&s).unwrap();
        s.now_s = 608.;
        assert_eq!(
            w.eval(&s).unwrap()[0].fix_kind.as_deref(),
            Some("clear_takeover")
        );
        assert!(!w.alerts.contains_key("picture_black"));
        assert!(w.handle("takeover_long", "unknown").is_err());
        s.now_s = 607.;
        assert!(w.eval(&s).is_err());
    }
    #[test]
    fn threshold_edges_and_recovery_reset_the_timer() {
        let mut w = Watchdog::default();
        let mut s = WatchdogSignals {
            session_id: "mix".into(),
            streaming: true,
            now_s: 5.,
            session_elapsed_s: 5.,
            master_db: Some(-60.),
            mean_luma: Some(16. / 255.),
            av_skew_ms: Some(-300.),
            bitrate_kbps: Some(1000.),
            ..Default::default()
        };
        assert!(w.eval(&s).unwrap().is_empty());
        s.now_s = 6.;
        s.master_db = Some(-61.);
        w.eval(&s).unwrap();
        s.now_s = 8.;
        s.master_db = Some(-50.);
        w.eval(&s).unwrap();
        s.now_s = 9.;
        s.master_db = Some(-61.);
        w.eval(&s).unwrap();
        s.now_s = 11.;
        assert!(w.eval(&s).unwrap().is_empty());
        s.now_s = 12.;
        assert_eq!(w.eval(&s).unwrap()[0].id, "program_silent");
    }
    #[test]
    fn missing_telemetry_does_not_claim_recovery() {
        let mut w = Watchdog::default();
        let mut s = sample(5.);
        w.eval(&s).unwrap();
        s.now_s = 6.;
        s.mic_muted = None;
        w.eval(&s).unwrap();
        assert!(!w.alerts["mic_muted"].signal_available);
        s.now_s = 7.;
        s.mic_muted = Some(false);
        w.eval(&s).unwrap();
        assert!(!w.alerts.contains_key("mic_muted"));
    }
    #[test]
    fn snooze_survives_recovery_and_expires_without_telemetry() {
        let mut w = Watchdog::default();
        let mut s = sample(5.);
        w.eval(&s).unwrap();
        w.handle("mic_muted", "snooze_session").unwrap();
        s.now_s = 6.;
        s.mic_muted = Some(false);
        w.eval(&s).unwrap();
        assert!(!w.alerts.contains_key("mic_muted"));
        s.now_s = 7.;
        s.mic_muted = Some(true);
        w.eval(&s).unwrap();
        assert_eq!(w.alerts["mic_muted"].status, "snoozed");
        w.handle("mic_muted", "snooze_10m").unwrap();
        s.now_s = 607.;
        s.mic_muted = None;
        w.eval(&s).unwrap();
        assert_eq!(w.alerts["mic_muted"].status, "active");
        assert!(!w.alerts["mic_muted"].signal_available);
    }
}
