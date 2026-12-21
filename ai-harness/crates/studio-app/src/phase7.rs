//! Room actions share the existing native controller and bounded media queue.
use super::*;

impl Phase6 {
    pub(super) fn phase7(&self, op: &str, args: Value) -> StudioResult<Value> {
        match op {
            "grade" => self.grade(args),
            "recordings" => {
                let directory = self.root.join("target/recordings");
                let mut rows = vec![];
                if directory.is_dir() {
                    for entry in std::fs::read_dir(directory)
                        .map_err(|e| e.to_string())?
                        .take(2000)
                    {
                        let entry = entry.map_err(|e| e.to_string())?;
                        let path = entry.path();
                        if path.extension().is_some_and(|e| {
                            ["mkv", "mp4", "wav"]
                                .iter()
                                .any(|v| e.eq_ignore_ascii_case(v))
                        }) {
                            let metadata = entry.metadata().map_err(|e| e.to_string())?;
                            if metadata.is_file() {
                                rows.push(json!({"name":entry.file_name().to_string_lossy(),"path":path,"bytes":metadata.len(),"modified":metadata.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d|d.as_secs())}));
                            }
                        }
                    }
                }
                rows.sort_by_key(|r| std::cmp::Reverse(r["modified"].as_u64().unwrap_or(0)));
                rows.truncate(100);
                Ok(json!(rows))
            }
            "proposal" => {
                if args == json!({}) {
                    return Ok(self.data.lock().unwrap().proposal.clone());
                }
                let preset = args["preset"]
                    .as_str()
                    .ok_or("Choose a processing preset")?;
                if ![
                    "silence-trim",
                    "crispvoice",
                    "speaker-switch",
                    "clean-cut",
                    "condensed",
                ]
                .contains(&preset)
                {
                    return Err("Unknown proposal preset".into());
                }
                let config = args.get("config").cloned().ok_or("Select media first")?;
                if config["file"].as_str().is_none_or(str::is_empty)
                    && config["mapping"].as_array().is_none_or(Vec::is_empty)
                {
                    return Err("Choose a recording or camera mapping first".into());
                }
                let proposal = json!({"id":uuid::Uuid::new_v4().to_string(),"preset":preset,"config":config,"status":"proposed","review_required":true});
                let mut data = self.data.lock().unwrap();
                if data.proposal["status"] == "applying" {
                    return Err("Wait for the current proposal to queue".into());
                }
                data.proposal = proposal.clone();
                Ok(proposal)
            }
            "proposal_review" | "proposal_dismiss" | "proposal_apply" => {
                // Keep review/apply transitions atomic so concurrent clicks cannot
                // queue the same edit twice. Queuing never rewrites an original.
                let mut data = self.data.lock().unwrap();
                let proposal = &mut data.proposal;
                if !proposal.is_object() || args["id"] != proposal["id"] {
                    return Err("Proposal is no longer current".into());
                }
                let status = proposal["status"].as_str().unwrap_or("");
                if !["proposed", "reviewed"].contains(&status) {
                    return Err("Proposal already resolved".into());
                }
                if op == "proposal_apply" {
                    if status != "reviewed" {
                        return Err("Review this proposal before applying it".into());
                    }
                    let job = json!({"preset":proposal["preset"],"config":proposal["config"]});
                    proposal["status"] = json!("applying");
                    drop(data);
                    match self.queue_job(job) {
                        Ok(job) => {
                            let mut data = self.data.lock().unwrap();
                            data.proposal["status"] = json!("applied");
                            data.proposal["job"] = job;
                            Ok(data.proposal.clone())
                        }
                        Err(error) => {
                            self.data.lock().unwrap().proposal["status"] = json!("reviewed");
                            Err(error)
                        }
                    }
                } else {
                    proposal["status"] = json!(if op == "proposal_review" {
                        "reviewed"
                    } else {
                        "dismissed"
                    });
                    Ok(proposal.clone())
                }
            }
            "export" => self.queue_job(json!({"preset":"export","config":args})),
            _ => Err("Unknown room action".into()),
        }
    }
    fn grade(&self, args: Value) -> StudioResult<Value> {
        let scene = args["scene"].as_str().ok_or("Select a scene")?;
        let source = args["source"].as_str().ok_or("Select a video source")?;
        let number = |key: &str, low: f64, high: f64| -> StudioResult<f64> {
            let v = args[key]
                .as_f64()
                .ok_or_else(|| format!("{key} must be a number"))?;
            if !v.is_finite() || !(low..=high).contains(&v) {
                return Err(format!("{key} is out of range"));
            }
            Ok(v)
        };
        let exposure = number("exposure", -2., 2.)?;
        let contrast = number("contrast", -1., 1.)?;
        let temperature = number("temperature", -1., 1.)?;
        let tint = number("tint", -1., 1.)?;
        let saturation = number("saturation", -1., 2.)?;
        let channel = |v: f64| (v.clamp(0., 1.) * 255.).round() as u32;
        let color = channel(1. - (-temperature).max(0.) * 0.3 - tint.max(0.) * 0.1)
            | (channel(1. - tint.abs() * 0.25) << 8)
            | (channel(1. - temperature.max(0.) * 0.3 - (-tint).max(0.) * 0.1) << 16)
            | 0xff000000;
        if args["look"]
            .as_str()
            .is_some_and(|look| !["neutral", "warm", "cool"].contains(&look))
        {
            return Err("Unknown LUT preset".into());
        }
        let settings = json!({"brightness":exposure * 0.15,"contrast":contrast,"saturation":saturation,"color_multiply":color,"color_add":0,"opacity":1.0});
        let boot = self.studio.bootstrap()?;
        let item = boot
            .scenes
            .iter()
            .find(|s| s.name == scene)
            .and_then(|s| s.items.iter().find(|i| i.source.name == source))
            .ok_or("Source is not in this scene")?;
        let name = "Studio primaries";
        self.tool("obs_manage_filter", json!({"scene":scene,"source":source,"name":name,"action":if item.source.filters.iter().any(|f| f.name == name) {"update"} else {"add"},"kind":"color_filter_v2","enabled":true,"settings":settings}))?;
        if let Some(look) = args["look"].as_str() {
            let name = "Studio look";
            let exists = item.source.filters.iter().any(|f| f.name == name);
            if look != "neutral" || exists {
                self.tool("obs_manage_filter", json!({"scene":scene,"source":source,"name":name,"action":if exists {"update"} else {"add"},"kind":"clut_filter","enabled":look != "neutral","settings":{"image_path":lut(&self.root, look)?,"clut_amount":1.0}}))?;
            }
        }
        Ok(
            json!({"source":source,"settings":settings,"native_filter":"color_filter_v2","exposure_mapping":"OBS linear brightness lift: control x 0.15"}),
        )
    }
}

/// OBS converts CUBE entries to linear light before sampling. Two corner
/// samples therefore lift shadows; a 17-point grid retains the intended curve.
/// Generate each immutable preset once outside the bundled frontend and hot path.
fn lut(root: &std::path::Path, look: &str) -> StudioResult<PathBuf> {
    use std::fmt::Write;
    static WRITE: Mutex<()> = Mutex::new(());
    let _guard = WRITE.lock().map_err(|_| "LUT cache unavailable")?;
    let gains = match look {
        "neutral" => [1., 1., 1.],
        "warm" => [1., 0.97, 0.88],
        "cool" => [0.9, 0.98, 1.],
        _ => return Err("Unknown LUT preset".into()),
    };
    let directory = root.join("target/looks");
    let path = directory.join(format!("{look}-17-v1.cube"));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 100_000) {
        return Ok(path);
    }
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let mut cube = String::with_capacity(140_000);
    writeln!(
        cube,
        "TITLE \"Studio {look}\"\nLUT_3D_SIZE 17\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 1 1"
    )
    .unwrap();
    for b in 0..17 {
        for g in 0..17 {
            for r in 0..17 {
                writeln!(
                    cube,
                    "{:.6} {:.6} {:.6}",
                    r as f64 / 16. * gains[0],
                    g as f64 / 16. * gains[1],
                    b as f64 / 16. * gains[2]
                )
                .unwrap();
            }
        }
    }
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = std::fs::write(&temporary, cube).and_then(|_| std::fs::rename(&temporary, &path));
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result.map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lut_grid_has_complete_ordered_samples_and_stable_cache() {
        let d = tempfile::tempdir().unwrap();
        let path = lut(d.path(), "warm").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let samples: Vec<Vec<f64>> = text
            .lines()
            .skip(4)
            .map(|line| {
                line.split_whitespace()
                    .map(|s| s.parse().unwrap())
                    .collect()
            })
            .collect();
        assert_eq!(samples.len(), 17 * 17 * 17);
        assert_eq!(samples[0], [0., 0., 0.]);
        assert_eq!(samples[1], [0.0625, 0., 0.]);
        assert_eq!(samples[17], [0., 0.060625, 0.]);
        assert_eq!(samples.last().unwrap(), &[1., 0.97, 0.88]);
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(lut(d.path(), "warm").unwrap(), path);
        assert_eq!(
            std::fs::metadata(path).unwrap().modified().unwrap(),
            modified
        );
        assert!(lut(d.path(), "../outside").is_err());
    }
    #[test]
    fn proposals_require_review_and_current_identity() {
        let d = tempfile::tempdir().unwrap();
        let studio = StudioState::mock().unwrap();
        let s = Phase6::new(studio.clone(), d.path().into());
        let media = d.path().join("recording.wav");
        std::fs::write(&media, []).unwrap();
        assert!(s
            .request(
                "proposal",
                json!({"preset":"silence-trim","config":{"file":""}})
            )
            .is_err());
        let p = s
            .request(
                "proposal",
                json!({"preset":"silence-trim","config":{"file":media}}),
            )
            .unwrap();
        assert!(s.request("proposal_apply", json!({"id":p["id"]})).is_err());
        assert!(s.request("proposal_review", json!({"id":"stale"})).is_err());
        assert_eq!(
            s.request("proposal_review", json!({"id":p["id"]})).unwrap()["status"],
            "reviewed"
        );
        assert_eq!(
            s.request("proposal_dismiss", json!({"id":p["id"]}))
                .unwrap()["status"],
            "dismissed"
        );
        assert!(s.request("proposal_apply", json!({"id":p["id"]})).is_err());
        assert_eq!(s.request("recordings", json!({})).unwrap(), json!([]));
        studio.shutdown().unwrap();
    }
    #[test]
    fn grade_validates_and_updates_real_controller_filters() {
        let d = tempfile::tempdir().unwrap();
        let studio = StudioState::mock().unwrap();
        let s = Phase6::new(studio.clone(), d.path().into());
        let boot = studio.bootstrap().unwrap();
        let scene = &boot.scenes[0];
        let source = &scene.items[0].source.name;
        let mut args = json!({"scene":scene.name,"source":source,"exposure":0.2,"contrast":0.1,"temperature":0.2,"tint":-0.1,"saturation":0.1,"look":"neutral"});
        let result = s.request("grade", args.clone()).unwrap();
        assert_eq!(result["native_filter"], "color_filter_v2");
        s.request("grade", args.clone()).unwrap();
        let boot = studio.bootstrap().unwrap();
        assert_eq!(
            boot.scenes[0].items[0]
                .source
                .filters
                .iter()
                .filter(|f| f.name == "Studio primaries")
                .count(),
            1
        );
        args["temperature"] = json!(2);
        assert!(s.request("grade", args).is_err());
        studio.shutdown().unwrap();
    }
}
