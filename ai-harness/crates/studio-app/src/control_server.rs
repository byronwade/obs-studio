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
    crate::security::register_origin(format!(
        "http://127.0.0.1:{}",
        listener.local_addr().unwrap().port()
    ));
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let receipt =
        json!({"url":format!("http://127.0.0.1:{port}/#token={token}"),"pid":std::process::id()});
    std::fs::create_dir_all(state.root.join("target")).map_err(|e| e.to_string())?;
    let receipt_path = state.root.join("target/phase6-server.json");
    let pending = receipt_path.with_extension("private");
    std::fs::write(&pending, []).map_err(|e| e.to_string())?;
    crate::security::private_path(&pending, false)?;
    std::fs::write(&pending, receipt.to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(pending, receipt_path).map_err(|e| e.to_string())?;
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
pub(crate) fn response(
    s: &mut TcpStream,
    status: &str,
    mime: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write!(s,"HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {}\r\nReferrer-Policy: no-referrer\r\n\r\n",body.len(),crate::security::CSP)?;
    s.write_all(body)?;
    s.flush()?;
    if status.starts_with(['4', '5']) {
        // Send a FIN before boundedly draining rejected body bytes. On Winsock,
        // closing with unread request data can reset away the 401/413 response.
        let _ = s.shutdown(std::net::Shutdown::Write);
        let _ = s.set_read_timeout(Some(Duration::from_millis(20)));
        let deadline = std::time::Instant::now() + Duration::from_millis(100);
        let mut drained = 0;
        let mut buffer = [0u8; 4096];
        while drained < 131072 && std::time::Instant::now() < deadline {
            match s.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => drained += n,
            }
        }
    }
    Ok(())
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
            return response(
                s,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"Invalid headers",
            )
            .map_err(|e| e.to_string());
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
    if header_end > 8192 {
        return response(
            s,
            "431 Request Header Fields Too Large",
            "text/plain",
            b"Headers too large",
        )
        .map_err(|e| e.to_string());
    }
    let header = String::from_utf8_lossy(&bytes[..header_end]).to_string();
    let first = header.lines().next().unwrap_or("");
    let path = first
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/");
    if let Err(status) = crate::security::validate_headers(
        &header,
        s.local_addr().map_err(|e| e.to_string())?.port(),
        false,
    ) {
        return response(
            s,
            if status == 400 {
                "400 Bad Request"
            } else if status == 413 {
                "413 Payload Too Large"
            } else {
                "403 Forbidden"
            },
            "text/plain",
            b"Invalid request origin or host",
        )
        .map_err(|e| e.to_string());
    }
    if path == "/api" || path == "/api/chat/stream" {
        let authorized = crate::security::header(&header, "x-studio-token")
            .ok()
            .flatten()
            .is_some_and(|v| crate::security::token_equal(v, token));
        if !authorized {
            return response(
                s,
                "401 Unauthorized",
                "application/json",
                br#"{"error":"Capability required"}"#,
            )
            .map_err(|e| e.to_string());
        }
        if !first.starts_with("POST ") {
            return response(s, "405 Method Not Allowed", "text/plain", b"POST required")
                .map_err(|e| e.to_string());
        }
        let length = match crate::security::header(&header, "content-length")
            .ok()
            .flatten()
            .and_then(|v| v.parse::<usize>().ok())
        {
            Some(n) => n,
            None => {
                return response(
                    s,
                    "400 Bad Request",
                    "text/plain",
                    b"Content-Length required",
                )
                .map_err(|e| e.to_string())
            }
        };
        if length > 65536 {
            return response(s, "413 Payload Too Large", "text/plain", b"Body too large")
                .map_err(|e| e.to_string());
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
        let req: Value = match serde_json::from_slice(&bytes[header_end..header_end + length]) {
            Ok(v) => v,
            Err(_) => {
                return response(s, "400 Bad Request", "text/plain", b"Invalid JSON")
                    .map_err(|e| e.to_string())
            }
        };
        let args = req.get("args").cloned().unwrap_or(json!({}));
        if crate::security::validate_paths(&args, &state.root).is_err() {
            return response(
                s,
                "400 Bad Request",
                "application/json",
                br#"{"error":"Invalid local media path"}"#,
            )
            .map_err(|e| e.to_string());
        }
        if path == "/api/chat/stream" {
            s.set_write_timeout(Some(Duration::from_secs(5)))
                .map_err(|e| e.to_string())?;
            write!(s,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {}\r\n\r\n",crate::security::CSP).map_err(|e|e.to_string())?;
            let socket = std::sync::Arc::new(std::sync::Mutex::new(
                s.try_clone().map_err(|e| e.to_string())?,
            ));
            let progress: crate::ai_chat::Progress = std::sync::Arc::new(move |event| {
                if let Ok(mut socket) = socket.lock() {
                    let _ = write!(socket, "data: {}\n\n", obs_bridge::redact(event));
                    let _ = socket.flush();
                }
            });
            let result = state.chat_stream(args, progress.clone());
            progress(match result {
                Ok(v) => json!({"type":"complete","result":v}),
                Err(_) => {
                    json!({"type":"error","error":"AI turn failed; check sign-in, input and runtime availability"})
                }
            });
            return Ok(());
        }
        let op = req["op"].as_str().unwrap_or("");
        let result = if op == "shutdown" {
            stop.store(true, Ordering::Release);
            Ok(json!({"shutdown":true}))
        } else {
            state.request(op, req.get("args").cloned().unwrap_or(json!({})))
        };
        let body = match result {
            Ok(v) => json!({"ok":true,"result":obs_bridge::redact(v)}),
            Err(e) => json!({"ok":false,"error":e}),
        };
        response(
            s,
            if body["ok"] == false
                && body["error"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Invalid path"))
            {
                "400 Bad Request"
            } else {
                "200 OK"
            },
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
    fn security_statuses_and_csp_are_enforced_over_real_sockets() {
        let root = tempfile::tempdir().unwrap();
        let studio = crate::StudioState::mock().unwrap();
        let state = Phase6::new(studio.clone(), root.path().into());
        for (extra, length, status) in [
            ("", 2, "401 Unauthorized"),
            ("X-Studio-Token: wrong\r\n", 2, "401 Unauthorized"),
            (
                "X-Studio-Token: fixture\r\nOrigin: https://evil.test\r\n",
                2,
                "403 Forbidden",
            ),
            (
                "X-Studio-Token: fixture\r\n",
                65537,
                "413 Payload Too Large",
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let state = state.clone();
            let server = std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                connection(&mut s, &state, "fixture", &AtomicBool::new(false)).unwrap();
            });
            let mut client = TcpStream::connect(addr).unwrap();
            write!(client,"POST /api HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{extra}Content-Length: {length}\r\n\r\n",addr.port()).unwrap();
            let mut output = String::new();
            client.read_to_string(&mut output).unwrap();
            server.join().unwrap();
            assert!(
                output.starts_with(&format!("HTTP/1.1 {status}")),
                "{output}"
            );
            assert!(output.contains("Content-Security-Policy: default-src 'none'"));
        }
        studio.shutdown().unwrap();
    }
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
