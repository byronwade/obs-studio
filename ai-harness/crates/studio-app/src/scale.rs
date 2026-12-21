//! Synthetic state exercises controller-size workloads without opening 240 devices.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub group: String,
    pub muted: bool,
    pub solo: bool,
    pub tracks: Vec<u8>,
    pub revision: u64,
}
#[derive(Default)]
pub struct ChannelStore {
    channels: Vec<Channel>,
    search: Vec<String>,
    revision: u64,
}
impl ChannelStore {
    pub fn seed(&mut self, count: usize) {
        self.revision += 1;
        let revision = self.revision;
        self.channels = ["camera", "microphone"]
            .into_iter()
            .flat_map(|kind| {
                (1..=count.min(1000)).map(move |i| Channel {
                    id: format!("{kind}-{i:03}"),
                    name: format!(
                        "{} {i:03}",
                        if kind == "camera" {
                            "Camera"
                        } else {
                            "Microphone"
                        }
                    ),
                    kind: kind.into(),
                    group: format!("Bank {}", (i - 1) / 20 + 1),
                    muted: false,
                    solo: false,
                    tracks: vec![1, 3],
                    revision,
                })
            })
            .collect();
        self.search = self
            .channels
            .iter()
            .map(|c| format!("{} {}", c.name, c.group).to_lowercase())
            .collect();
    }
    pub fn window(
        &self,
        kind: &str,
        query: &str,
        offset: usize,
        limit: usize,
        since: u64,
    ) -> Value {
        let query = query.to_lowercase();
        let mut rows = Vec::with_capacity(limit.min(100));
        let mut total = 0;
        let mut changed = 0;
        for (c, search) in self.channels.iter().zip(&self.search) {
            if (kind.is_empty() || c.kind == kind) && search.contains(&query) {
                total += 1;
                if c.revision > since {
                    if changed >= offset && rows.len() < limit.min(100) {
                        rows.push(c);
                    }
                    changed += 1;
                }
            }
        }
        json!({"rows":rows,"total":total,"revision":self.revision,"synthetic":true})
    }
    pub fn bulk(&mut self, ids: &[String], patch: &Value) -> Result<Value, String> {
        let tracks: Option<Vec<u8>> = patch
            .get("tracks")
            .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
            .transpose()?;
        if tracks
            .as_ref()
            .is_some_and(|t| t.iter().any(|n| !(1..=6).contains(n)))
        {
            return Err("Tracks must be 1–6".into());
        }
        self.revision += 1;
        let mut changed = 0;
        for c in &mut self.channels {
            if ids.contains(&c.id) {
                if let Some(v) = patch["muted"].as_bool() {
                    c.muted = v;
                }
                if let Some(v) = patch["solo"].as_bool() {
                    c.solo = v;
                }
                if let Some(v) = &tracks {
                    c.tracks = v.clone();
                }
                c.revision = self.revision;
                changed += 1;
            }
        }
        Ok(json!({"changed":changed,"revision":self.revision,"synthetic":true}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_120_cameras_120_mics_window_diff_filter_bulk_bounded() {
        let start = std::time::Instant::now();
        let mut store = ChannelStore::default();
        store.seed(120);
        assert_eq!(store.channels.len(), 240);
        let before = store.window("microphone", "", 0, 20, 0);
        assert_eq!(before["rows"].as_array().unwrap().len(), 20);
        let ids = store
            .channels
            .iter()
            .filter(|c| c.kind == "microphone")
            .map(|c| c.id.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            store
                .bulk(&ids, &json!({"muted":true,"solo":true,"tracks":[2,6]}))
                .unwrap()["changed"],
            120
        );
        assert!(store
            .channels
            .iter()
            .filter(|c| c.kind == "microphone")
            .all(|c| c.muted && c.solo && c.tracks == [2, 6]));
        assert_eq!(
            store.window("camera", "", 0, 20, before["revision"].as_u64().unwrap())["rows"],
            json!([])
        );
        assert_eq!(store.window("microphone", "119", 0, 20, 0)["total"], 1);
        assert!(serde_json::to_vec(&store.channels).unwrap().len() < 100_000);
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }
    #[test]
    fn invalid_routing_does_not_mutate_channels() {
        let mut s = ChannelStore::default();
        s.seed(120);
        let old = s.channels.clone();
        assert!(s
            .bulk(&["microphone-001".into()], &json!({"tracks":[7]}))
            .is_err());
        assert_eq!(old, s.channels);
    }
}
