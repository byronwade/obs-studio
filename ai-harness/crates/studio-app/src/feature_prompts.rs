use super::*;

impl Inner {
    /// Deliberately bounded local intent parser. Missing connection details are
    /// errors, never invented endpoints or credentials.
    pub(super) fn feature_prompt(&self, text: &str) -> StudioResult<Option<(&'static str, Value)>> {
        let lower = text.to_lowercase();
        let words = text.split_whitespace().collect::<Vec<_>>();
        let after = |key: &str| -> Option<String> {
            words
                .iter()
                .position(|w| w.eq_ignore_ascii_case(key))
                .and_then(|i| words.get(i + 1))
                .map(|s| s.trim_matches('"').to_owned())
        };
        let scene = self
            .server
            .controller
            .list_scenes()
            .get(self.active)
            .cloned();
        let current =
            || -> StudioResult<SceneInfo> { scene.clone().ok_or("Select a scene first".into()) };
        let result = if lower.contains("plugin") || lower.contains("capabilit") {
            (
                if lower.contains("capabilit") {
                    "obs_list_capabilities"
                } else {
                    "obs_list_plugins"
                },
                json!({}),
            )
        } else if lower.contains("import") && lower.contains("scene") {
            let path = text
                .find('{')
                .map(|i| text[i..].to_owned())
                .or_else(|| {
                    text.find("C:")
                        .or_else(|| text.find("c:"))
                        .map(|i| text[i..].trim_matches('"').to_owned())
                })
                .ok_or("Include the scene collection JSON or its absolute C: path")?;
            ("obs_import_scene_collection", json!({"json_or_path":path}))
        } else if lower.contains("studio mode") {
            (
                "obs_set_studio_mode",
                json!({"enabled":!lower.contains("off")&&!lower.contains("disable")}),
            )
        } else if lower.starts_with("preview ") {
            (
                "obs_set_preview_scene",
                json!({"name":text[8..].trim_matches('"')}),
            )
        } else if lower.contains("transition")
            && (lower.contains("program") || lower.contains("take preview"))
        {
            ("obs_transition_to_program", json!({}))
        } else if lower.contains("transition") {
            let kind = if lower.contains("stinger") {
                Some("obs_stinger_transition")
            } else if lower.contains("luma") {
                Some("luma_wipe_transition")
            } else if lower.contains("swipe") {
                Some("swipe_transition")
            } else if lower.contains("slide") {
                Some("slide_transition")
            } else if lower.contains("cut") {
                Some("cut_transition")
            } else if lower.contains("fade") {
                Some("fade_transition")
            } else {
                None
            };
            if let Some(kind) = kind {
                let duration = words
                    .iter()
                    .find_map(|w| w.trim_end_matches("ms").parse::<u32>().ok())
                    .unwrap_or(300);
                (
                    "obs_set_transition",
                    json!({"kind":kind,"duration_ms":duration,"settings":{}}),
                )
            } else {
                ("obs_list_transitions", json!({}))
            }
        } else if lower.contains("virtual cam") {
            (
                if lower.contains("stop") || lower.contains("disable") {
                    "obs_stop_virtual_cam"
                } else {
                    "obs_start_virtual_cam"
                },
                json!({}),
            )
        } else if lower.contains("replay") {
            if lower.contains("config") {
                let seconds = after("seconds")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(30);
                let mb = after("mb")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(512);
                (
                    "obs_configure_replay_buffer",
                    json!({"max_seconds":seconds,"max_mb":mb}),
                )
            } else {
                (
                    if lower.contains("save") {
                        "obs_save_replay"
                    } else if lower.contains("stop") {
                        "obs_stop_replay_buffer"
                    } else {
                        "obs_start_replay_buffer"
                    },
                    json!({}),
                )
            }
        } else if lower.contains("stream") && !lower.contains("screen") {
            if lower.contains("config")
                || lower.contains("rtmp://")
                || lower.contains("rtmps://")
                || lower.contains("srt://")
                || lower.contains("whip")
            {
                let url = words
                    .iter()
                    .find(|w| {
                        w.starts_with("rtmp://")
                            || w.starts_with("rtmps://")
                            || w.starts_with("srt://")
                            || w.starts_with("https://")
                    })
                    .ok_or("Include the RTMP, WHIP HTTPS, or SRT endpoint")?;
                let key = after("key")
                    .or_else(|| after("token"))
                    .ok_or("Include key <stream key> or token <WHIP bearer token>")?;
                let protocol = if url.starts_with("srt:") {
                    "srt"
                } else if url.starts_with("https:") {
                    "whip"
                } else {
                    "rtmp"
                };
                (
                    "obs_configure_stream",
                    json!({"config":{"service":"Custom","protocol":protocol,"server_url":url,"stream_key":key}}),
                )
            } else {
                (
                    if lower.contains("stop") {
                        "obs_stop_stream"
                    } else {
                        "obs_start_stream"
                    },
                    json!({}),
                )
            }
        } else if lower.contains("profile") {
            if lower.contains("list") || lower == "profiles" {
                ("obs_list_profiles", json!({}))
            } else {
                let index = lower.find("profile").unwrap() + 7;
                (
                    "obs_set_profile",
                    json!({"name":text[index..].trim().trim_matches('"')}),
                )
            }
        } else if lower.contains("encoder")
            || lower.contains("nvenc")
            || lower.contains("amf")
            || lower.contains("x264")
        {
            let encoder = if lower.contains("nvenc") {
                "jim_nvenc"
            } else if lower.contains("hevc") {
                "amd_amf_hevc"
            } else if lower.contains("amf") {
                "amd_amf_h264"
            } else {
                "obs_x264"
            };
            let rate = if lower.contains("cqp") {
                "CQP"
            } else if lower.contains("vbr") {
                "VBR"
            } else {
                "CBR"
            };
            let bitrate = after("bitrate")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(12000);
            let cqp = after("cqp")
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(20);
            let container = if lower.contains("hybrid_mp4") {
                "hybrid_mp4"
            } else if lower.contains("mp4") {
                "mp4"
            } else if lower.contains("mov") {
                "mov"
            } else {
                "mkv"
            };
            (
                "obs_configure_encoder",
                json!({"encoder_id":encoder,"rate_control":rate,"bitrate_kbps":bitrate,"cqp":cqp,"preset":after("preset").unwrap_or(if encoder=="obs_x264"{"veryfast"}else{"p5"}.into()),"container":container,"auto_remux":lower.contains("remux")}),
            )
        } else if lower.contains("monitor") && lower.contains("audio") {
            let sources = self.server.controller.list_audio_sources();
            let s = sources
                .iter()
                .find(|s| lower.contains(&s.name.to_lowercase()))
                .or_else(|| {
                    sources
                        .iter()
                        .find(|s| s.name.to_lowercase().contains("shure"))
                })
                .or_else(|| {
                    sources.iter().find(|s| {
                        matches!(
                            s.kind,
                            SourceKind::AudioInput
                                | SourceKind::AudioOutput
                                | SourceKind::CameraDshow
                        )
                    })
                })
                .ok_or("Add an audio source first")?;
            let monitoring = if lower.contains("off") || lower.contains("none") {
                "none"
            } else if lower.contains("only") {
                "monitor_only"
            } else {
                "monitor_and_output"
            };
            (
                "obs_set_audio_mixer",
                json!({"source":s.id,"monitoring":monitoring}),
            )
        } else if lower.contains("hotkey") {
            if lower.contains("list") {
                ("obs_list_hotkeys", json!({}))
            } else {
                let action = after("action")
                    .or_else(|| after("hotkey"))
                    .ok_or("Specify hotkey <action> keys <Ctrl+Shift+F9>")?;
                if lower.contains("trigger") {
                    ("obs_trigger_hotkey", json!({"action":action}))
                } else {
                    let keys = after("keys").ok_or("Include keys <Ctrl+Shift+F9>")?;
                    ("obs_set_hotkey", json!({"action":action,"keys":[keys]}))
                }
            }
        } else if lower.contains("stats") || lower.contains("diagnostic") {
            ("obs_get_stats", json!({}))
        } else if lower.contains("droidcam")
            && !lower.contains("pip")
            && !lower.contains("overhead")
        {
            let s = current()?;
            let ip = words
                .iter()
                .find_map(|w| w.parse::<std::net::Ipv4Addr>().ok())
                .map(|ip| ip.to_string());
            let name = s
                .items
                .iter()
                .find(|i| i.source.kind.obs_id() == "droidcam_obs")
                .map(|i| i.source.name.clone())
                .unwrap_or("DroidCam OBS".into());
            let config = DroidCamConfig {
                wifi_ip: ip,
                wifi_port: after("port").and_then(|v| v.parse().ok()),
                usb_device: after("usb"),
                resolution: after("resolution").unwrap_or("1920x1080".into()),
                enable_audio: lower.contains("audio"),
                ..Default::default()
            };
            (
                "obs_configure_droidcam",
                json!({"scene":s.name,"name":name,"config":config}),
            )
        } else {
            return Ok(None);
        };
        Ok(Some(result))
    }
}
