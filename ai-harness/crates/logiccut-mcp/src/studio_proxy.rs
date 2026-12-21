//! Connect external agents to an already-running capability-protected Studio.
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Read, Write},
    net::TcpStream,
    path::Path,
    time::Duration,
};

fn call(root: &Path, name: &str, args: Value) -> Result<Value, String> {
    let catalog = logiccut_mcp::tools();
    let tool = catalog
        .iter()
        .find(|t| t["name"] == name)
        .ok_or("Unknown Studio tool")?;
    if !jsonschema::is_valid(&tool["inputSchema"], &args) {
        return Err("Invalid tool arguments".into());
    }
    let path = root.join("target/phase6-server.json");
    if std::fs::metadata(&path)
        .map_err(|_| "Start LogicCut Studio before connecting an agent")?
        .len()
        > 4096
    {
        return Err("Invalid Studio connection receipt".into());
    }
    let receipt: Value =
        serde_json::from_slice(&std::fs::read(path).map_err(|_| "Studio connection unavailable")?)
            .map_err(|_| "Invalid Studio connection receipt")?;
    let url = receipt["url"].as_str().ok_or("Studio URL unavailable")?;
    let (authority, token) = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|v| v.split_once("/#token="))
        .ok_or("Studio must use authenticated IPv4 loopback")?;
    let port: u16 = authority.parse().map_err(|_| "Invalid Studio port")?;
    if port == 0 || token.len() > 128 || !token.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    {
        return Err("Invalid Studio capability".into());
    }
    let mut stream =
        TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(3))
            .map_err(|_| "Studio is not running or its connection receipt is stale")?;
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    let body = json!({"op":"tool","args":{"tool":name,"arguments":args}}).to_string();
    write!(stream, "POST /api HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nX-Studio-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|_| "Studio request failed")?;
    let mut response = String::new();
    stream
        .take(2_000_001)
        .read_to_string(&mut response)
        .map_err(|_| "Studio response failed")?;
    if response.len() > 2_000_000 {
        return Err("Studio response exceeded limit".into());
    }
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or("Invalid Studio response")?;
    if !headers.starts_with("HTTP/1.1 200 ") {
        return Err(
            "Studio rejected the connection; restart the agent after Studio is ready".into(),
        );
    }
    let value: Value = serde_json::from_str(body).map_err(|_| "Invalid Studio JSON")?;
    if value["ok"] != true {
        return Err(value["error"]
            .as_str()
            .unwrap_or("Studio tool failed")
            .into());
    }
    Ok(value["result"].clone())
}
pub fn serve(root: &Path) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::BufWriter::new(io::stdout().lock());
    // read_until with a cap avoids an unbounded agent-supplied line allocation.
    let mut input = stdin.lock();
    loop {
        let mut bytes = Vec::new();
        let length = input.by_ref().take(65537).read_until(b'\n', &mut bytes)?;
        if length == 0 {
            break;
        }
        if length > 65536 {
            return Err(io::Error::other("MCP request exceeds 64 KiB"));
        }
        let request: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => {
                writeln!(
                    stdout,
                    "{}",
                    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
                )?;
                stdout.flush()?;
                continue;
            }
        };
        let Some(id) = request.get("id") else {
            continue;
        };
        let result = if request["jsonrpc"] != "2.0"
            || !(id.is_null() || id.is_string() || id.is_number())
        {
            Err("Invalid JSON-RPC request".into())
        } else {
            match request["method"].as_str().unwrap_or("") {
                "initialize" => Ok(json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"logiccut-studio","version":env!("CARGO_PKG_VERSION")},"instructions":"Controls the running LogicCut Studio via authenticated loopback. Start Studio first."})),
                "ping" => Ok(json!({})),
                "tools/list" => Ok(json!({"tools":logiccut_mcp::tools()})),
                "tools/call" => call(root, request["params"]["name"].as_str().unwrap_or(""), request["params"].get("arguments").cloned().unwrap_or(json!({}))).map(|v|json!({"content":[{"type":"text","text":v.to_string()}],"structuredContent":{"data":v},"isError":false})),
                _ => Err("Unknown MCP method".into()),
            }
        };
        let response = match result {
            Ok(v) => json!({"jsonrpc":"2.0","id":id,"result":v}),
            Err(e) => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":e}}),
        };
        writeln!(stdout, "{}", obs_bridge::redact(response))?;
        stdout.flush()?;
    }
    Ok(())
}
