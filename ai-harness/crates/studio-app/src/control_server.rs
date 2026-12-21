//! Loopback only, random port and per-process capability. Four bounded workers.
use crate::{Phase6, StudioResult};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
pub fn serve(state: Phase6) -> StudioResult<()> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let token = uuid::Uuid::new_v4().to_string();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let receipt =
        json!({"url":format!("http://127.0.0.1:{port}/#token={token}"),"pid":std::process::id()});
    std::fs::create_dir_all(state.root.join("target")).map_err(|e| e.to_string())?;
    std::fs::write(
        state.root.join("target/phase6-server.json"),
        receipt.to_string(),
    )
    .map_err(|e| e.to_string())?;
    let listener = Arc::new(listener);
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let workers = (0..4)
        .map(|_| {
            let listener = listener.clone();
            let token = token.clone();
            let state = state.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut s, _)) => {
                            let _ = connection(&mut s, &state, &token, &stop);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(15))
                        }
                        Err(_) => break,
                    }
                }
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        let _ = worker.join();
    }
    state.studio.shutdown()?;
    Ok(())
}
fn response(s: &mut TcpStream, status: &str, mime: &str, body: &[u8]) -> std::io::Result<()> {
    write!(s,"HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n",body.len())?;
    s.write_all(body)
}
fn connection(
    s: &mut TcpStream,
    state: &Phase6,
    token: &str,
    stop: &AtomicBool,
) -> StudioResult<()> {
    // Winsock accepts inherit the listener's nonblocking flag. Deadlines
    // require blocking clients, including when headers and bodies arrive apart.
    s.set_nonblocking(false).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    let start = std::time::Instant::now();
    let mut bytes = Vec::with_capacity(4096);
    let mut b = [0u8; 2048];
    let header_end = loop {
        if start.elapsed() > Duration::from_secs(3) || bytes.len() > 8192 {
            return Err("Request headers too large or slow".into());
        }
        let n = s.read(&mut b).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        bytes.extend_from_slice(&b[..n]);
        if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let header = String::from_utf8_lossy(&bytes[..header_end]).to_string();
    let first = header.lines().next().unwrap_or("");
    let path = first
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/");
    let host_ok = header
        .lines()
        .any(|l| l.to_lowercase().starts_with("host: 127.0.0.1:"));
    if !host_ok {
        return response(s, "403 Forbidden", "text/plain", b"Invalid host")
            .map_err(|e| e.to_string());
    }
    if path == "/api" {
        let authorized = header.lines().any(|l| {
            l.split_once(':')
                .is_some_and(|(k, v)| k.eq_ignore_ascii_case("x-studio-token") && v.trim() == token)
        });
        if !first.starts_with("POST ") || !authorized {
            return response(
                s,
                "403 Forbidden",
                "application/json",
                br#"{"error":"Capability required"}"#,
            )
            .map_err(|e| e.to_string());
        }
        let length = header
            .lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        if length > 65536 {
            return Err("Body too large".into());
        }
        while bytes.len() < header_end + length {
            if start.elapsed() > Duration::from_secs(4) {
                return Err("Slow request body".into());
            }
            let n = s.read(&mut b).map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("Incomplete body".into());
            }
            bytes.extend_from_slice(&b[..n]);
        }
        let req: Value = serde_json::from_slice(&bytes[header_end..header_end + length])
            .map_err(|e| e.to_string())?;
        let op = req["op"].as_str().unwrap_or("");
        let result = if op == "shutdown" {
            stop.store(true, Ordering::Release);
            Ok(json!({"shutdown":true}))
        } else {
            state.request(op, req.get("args").cloned().unwrap_or(json!({})))
        };
        let body = match result {
            Ok(v) => json!({"ok":true,"result":v}),
            Err(e) => json!({"ok":false,"error":e}),
        };
        response(
            s,
            "200 OK",
            "application/json",
            &serde_json::to_vec(&body).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    } else {
        let (file, mime) = match path {
            "/" | "/prototype.html" => ("prototype.html", "text/html; charset=utf-8"),
            "/studio.js" => ("studio.js", "text/javascript; charset=utf-8"),
            "/studio.css" => ("studio.css", "text/css; charset=utf-8"),
            "/Inter.woff2" => ("Inter.woff2", "font/woff2"),
            "/GeistMono.woff2" => ("GeistMono.woff2", "font/woff2"),
            _ => {
                return response(s, "404 Not Found", "text/plain", b"Not found")
                    .map_err(|e| e.to_string())
            }
        };
        let data =
            std::fs::read(state.root.join("studio-ui").join(file)).map_err(|e| e.to_string())?;
        response(s, "200 OK", mime, &data).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonblocking_accept_handles_delayed_headers_and_split_body() {
        let root = tempfile::tempdir().unwrap();
        let studio = crate::StudioState::mock().unwrap();
        let state = Phase6::new(studio.clone(), root.path().into());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut stream = loop {
                if let Ok((s, _)) = listener.accept() {
                    break s;
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            stream.set_nonblocking(true).unwrap();
            connection(&mut stream, &state, "fixture", &AtomicBool::new(false)).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let body = br#"{"op":"settings","args":{}}"#;
        write!(client,"POST /api HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Studio-Token: fixture\r\nContent-Length: {}\r\n\r\n",address.port(),body.len()).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        client.write_all(&body[..8]).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        client.write_all(&body[8..]).unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        let value: Value =
            serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(value["ok"], true);
        server.join().unwrap();
        studio.shutdown().unwrap();
    }
}
