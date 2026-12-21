use logiccut_mcp::*;
use serde_json::{json, Value};
use std::io::Write;

fn request(server: &mut McpServer, method: &str, params: Value) -> Value {
    let response = server
        .handle_request(
            &json!({"jsonrpc":"2.0","id":42,"method":method,"params":params}).to_string(),
        )
        .unwrap();
    let response: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["id"], 42);
    response
}
fn call(server: &mut McpServer, name: &str, args: Value) -> Value {
    let response = request(server, "tools/call", json!({"name":name,"arguments":args}));
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(response["result"]["isError"], false, "{response}");
    let text: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, response["result"]["structuredContent"]);
    text["data"].clone()
}
#[test]
fn handshake_capabilities_notifications_and_ping() {
    let mut server = McpServer::default();
    let response = request(
        &mut server,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    assert_eq!(response["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(
        response["result"]["capabilities"]["tools"]["listChanged"],
        false
    );
    assert_eq!(
        response["result"]["serverInfo"]["name"],
        "logiccut-obs-studio"
    );
    assert!(server
        .handle_request(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none());
    assert!(server.initialized);
    assert!(server
        .handle_request(r#"{"jsonrpc":"2.0","method":"ping"}"#)
        .is_none());
    assert_eq!(request(&mut server, "ping", json!({}))["result"], json!({}));
    assert_eq!(
        request(&mut server, "initialize", json!({}))["error"]["code"],
        -32602
    );
}
#[test]
fn all_tools_have_valid_complete_json_schemas() {
    let mut server = McpServer::default();
    let response = request(&mut server, "tools/list", json!({}));
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 43);
    let names = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(names.len(), 43);
    for tool in tools {
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert!(schema["properties"].is_object());
        assert!(!tool["description"].as_str().unwrap().is_empty());
        jsonschema::validator_for(schema).unwrap();
    }
    let transform = tools
        .iter()
        .find(|t| t["name"] == "obs_set_transform")
        .unwrap();
    let schema = &transform["inputSchema"];
    let validator = jsonschema::validator_for(schema).unwrap();
    assert!(validator.is_valid(&json!({"item_id":"item-1","transform":{"pos":[20,30],"scale":[0.5,0.5],"crop":{"left":0,"right":0,"top":0,"bottom":0}}})));
    assert!(!validator.is_valid(&json!({"item_id":"item-1","transform":{"pos":[20]}})));
    let source = tools
        .iter()
        .find(|t| t["name"] == "obs_add_source")
        .unwrap();
    assert!(!jsonschema::validator_for(&source["inputSchema"])
        .unwrap()
        .is_valid(&json!({"scene_id":"x","name":"X","kind":"droid_cam","settings":[]})));
}
#[test]
fn full_jsonrpc_studio_to_logiccut_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("full-workflow.mp4");
    let mut server = McpServer::default();
    request(
        &mut server,
        "initialize",
        json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"workflow","version":"1"}}),
    );
    let scene = call(
        &mut server,
        "obs_create_scene",
        json!({"name":"Field Diagnostic"}),
    );
    let mut items = vec![];
    for (name, kind, settings) in [
        ("DroidCam", "droid_cam", json!({"port":4747})),
        ("Display", "display_capture", json!({"monitor":0})),
        (
            "Browser",
            "browser",
            json!({"url":"about:blank","width":1920,"height":1080}),
        ),
    ] {
        items.push(call(
            &mut server,
            "obs_add_source",
            json!({"scene_id":scene["id"],"name":name,"kind":kind,"settings":settings}),
        ));
    }
    let camera = &items[0];
    call(
        &mut server,
        "obs_set_transform",
        json!({"item_id":camera["id"],"transform":{"pos":[1380,700],"scale":[0.25,0.25],"rot":0,"visible":true,"order":2}}),
    );
    for (name, kind, settings) in [
        (
            "Green screen",
            "chroma_key",
            json!({"key_color_type":"green","similarity":400}),
        ),
        (
            "Field LUT",
            "lut",
            json!({"image_path":"C:/LUTs/field.cube","clut_amount":1.0}),
        ),
    ] {
        call(
            &mut server,
            "obs_add_filter",
            json!({"source_id":camera["source"]["id"],"name":name,"kind":kind,"settings":settings}),
        );
    }
    let audio = call(
        &mut server,
        "obs_set_audio_tracks",
        json!({"source_id":camera["source"]["id"],"config":{"tracks":[1,2,3,4,5,6],"volume_db":-3,"muted":false,"sync_offset_ms":80}}),
    );
    assert_eq!(audio["audio"]["tracks"].as_array().unwrap().len(), 6);
    let recording = call(
        &mut server,
        "obs_start_recording",
        json!({"config":{"output_path":path,"container":"hybrid_mp4","encoder":"nvenc_h264","audio_tracks":[1,2,3,4,5,6],"fps":30,"resolution":[1920,1080]}}),
    );
    assert_eq!(recording["active"], true);
    server.controller.add_marker("Inspect valve").unwrap();
    let stopped = call(&mut server, "obs_stop_recording", json!({}));
    assert_eq!(stopped["active"], false);
    let manifest = std::path::PathBuf::from(stopped["manifest_path"].as_str().unwrap());
    assert!(manifest.is_file());
    let sidecar: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    let schema = serde_json::to_value(schemars::schema_for!(obs_bridge::StudioManifest)).unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(&sidecar)
        .unwrap();
    assert_eq!(sidecar["sources"].as_array().unwrap().len(), 3);
    let camera_source = sidecar["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == camera["source"]["id"])
        .unwrap();
    assert_eq!(camera_source["filters"].as_array().unwrap().len(), 2);
    assert_eq!(sidecar["markers"][0]["label"], "Inspect valve");
    let export = call(&mut server, "obs_export_scene_collection", json!({}));
    assert_eq!(export["current_scene"], "Field Diagnostic");
    assert_eq!(export["sources"].as_array().unwrap().len(), 4);
    let dispatched = call(
        &mut server,
        "logiccut_dispatch",
        json!({"command":"intake","recording":path,"manifest":manifest,"args":["--dry-run"]}),
    );
    assert_eq!(dispatched["accepted"], true);
    assert_eq!(server.runner.calls.len(), 1);
    assert_eq!(server.runner.calls[0].manifest.as_ref().unwrap(), &manifest);
    assert_eq!(
        call(&mut server, "obs_list_scenes", json!({}))
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
#[test]
fn rpc_errors_envelopes_and_invalid_parameters() {
    let mut s = McpServer::default();
    for (message, code) in [
        ("{", -32700),
        ("[]", -32600),
        ("null", -32600),
        (r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":1}"#, -32600),
    ] {
        let r: Value = serde_json::from_str(&s.handle_request(message).unwrap()).unwrap();
        assert_eq!(r["error"]["code"], code);
    }
    assert_eq!(
        request(&mut s, "missing", json!({}))["error"]["code"],
        -32601
    );
    assert_eq!(
        request(&mut s, "tools/call", json!({"name":"missing"}))["error"]["code"],
        -32602
    );
    for args in [
        json!({}),
        json!({"name":42}),
        json!({"name":"X","typo":true}),
    ] {
        assert_eq!(
            request(
                &mut s,
                "tools/call",
                json!({"name":"obs_create_scene","arguments":args})
            )["error"]["code"],
            -32602
        );
    }
    assert_eq!(
        request(
            &mut s,
            "tools/call",
            json!({"name":"obs_set_audio_tracks","arguments":{"source_id":"x","config":{"tracks":[7]}}})
        )["error"]["code"],
        -32602
    );
    assert_eq!(
        request(
            &mut s,
            "tools/call",
            json!({"name":"logiccut_dispatch","arguments":{"command":"publish"}})
        )["error"]["code"],
        -32602
    );
    assert_eq!(request(&mut s, "ping", json!([]))["error"]["code"], -32602);
    assert_eq!(
        request(&mut s, "tools/call", json!({"name":"obs_stop_recording"}))["result"]["isError"],
        true
    );
    assert!(s
        .handle_request(r#"{"jsonrpc":"2.0","method":"missing"}"#)
        .is_none());
    let r: Value = serde_json::from_str(
        &s.handle_request(r#"{"jsonrpc":"2.0","id":"client-7","method":"ping"}"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(r["id"], "client-7");
}
#[test]
fn process_runner_uses_argv_and_captures_output_without_a_shell() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("lc.py");
    std::fs::write(
        &script,
        "import json,sys\nprint(json.dumps(sys.argv[1:]))\nprint('diagnostic', file=sys.stderr)\n",
    )
    .unwrap();
    let mut runner = ProcessLogicCutRunner::new("python", &script);
    for command in [
        LogicCutCommand::Intake,
        LogicCutCommand::Greenscreen,
        LogicCutCommand::EditingCraft,
        LogicCutCommand::Render,
    ] {
        let name = command.as_str().to_owned();
        let value = runner
            .run(DispatchRequest {
                command,
                recording: Some(dir.path().join("take with spaces.mkv")),
                manifest: Some(dir.path().join("take.studio.json")),
                args: vec!["literal $(not-executed); & `text`".into()],
            })
            .unwrap();
        let args: Value = serde_json::from_str(value["stdout"].as_str().unwrap()).unwrap();
        assert_eq!(args[0], name);
        assert_eq!(args[2], "--studio-manifest");
        assert_eq!(args[4], "literal $(not-executed); & `text`");
        assert!(value["stderr"].as_str().unwrap().contains("diagnostic"));
    }
}
#[test]
fn process_runner_nonzero_exit_and_timeout_are_failures() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("lc.py");
    let req = || DispatchRequest {
        command: LogicCutCommand::Intake,
        recording: None,
        manifest: None,
        args: vec![],
    };
    std::fs::write(
        &script,
        "import sys\nprint('failure',file=sys.stderr)\nsys.exit(3)\n",
    )
    .unwrap();
    let mut runner = ProcessLogicCutRunner::new("python", &script);
    assert!(runner.run(req()).unwrap_err().contains("failure"));
    std::fs::write(&script, "import time\ntime.sleep(10)\n").unwrap();
    runner.timeout = std::time::Duration::from_millis(100);
    assert!(runner.run(req()).unwrap_err().contains("timed out"));
}
#[test]
fn stdio_binary_emits_only_responses_and_handles_multiple_lines() {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_logiccut-mcp"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, r#"{{"jsonrpc":"2.0","id":1,"method":"ping"}}"#).unwrap();
    writeln!(
        input,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();
    writeln!(input, "invalid json").unwrap();
    writeln!(input, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list"}}"#).unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let lines = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[1]["error"]["code"], -32700);
    assert_eq!(lines[2]["result"]["tools"].as_array().unwrap().len(), 43);
}

#[test]
fn phase3_jsonrpc_executes_every_tool_with_valid_schemas_and_no_secret_output() {
    let mut server = McpServer::default();
    call(
        &mut server,
        "obs_create_scene",
        json!({"name":"Main Cam + Green Screen"}),
    );
    call(&mut server, "obs_create_scene", json!({"name":"Preview"}));
    let cases: Vec<(String, Value)> =
        serde_json::from_str(include_str!("../../../scripts/phase3-cases.json")).unwrap();
    let tools = obs_bridge::feature_tools();
    let mut seen = std::collections::BTreeSet::new();
    for (name, args) in cases {
        let schema = &tools.iter().find(|t| t["name"] == name).unwrap()["inputSchema"];
        let validator = jsonschema::validator_for(schema).unwrap();
        assert!(validator.is_valid(&args), "{name}: {schema}");
        let response = call(&mut server, &name, args);
        assert!(!response.to_string().contains("PHASE3-SECRET"), "{name}");
        seen.insert(name);
    }
    assert_eq!(seen.len(), 31);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert!(seen.contains(name));
        let invalid = request(
            &mut server,
            "tools/call",
            json!({"name":name,"arguments":{"unexpected":true}}),
        );
        assert_eq!(invalid["error"]["code"], -32602, "{name}: {invalid}");
    }
}
