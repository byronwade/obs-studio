//! Measures real delivered HTTP frames, not the OBS compositor clock.
use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    time::Duration,
};

#[cfg(windows)]
fn resources() -> StudioResult<Value> {
    use std::ffi::c_void;
    #[repr(C)]
    struct Counters {
        size: u32,
        faults: u32,
        peak_ws: usize,
        ws: usize,
        peak_paged: usize,
        paged: usize,
        peak_nonpaged: usize,
        nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
        private: usize,
    }
    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        pid: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
        fn Process32FirstW(h: *mut c_void, e: *mut Entry) -> i32;
        fn Process32NextW(h: *mut c_void, e: *mut Entry) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }
    #[link(name = "psapi")]
    extern "system" {
        fn GetProcessMemoryInfo(h: *mut c_void, c: *mut Counters, size: u32) -> i32;
    }
    unsafe {
        let mut c: Counters = std::mem::zeroed();
        c.size = std::mem::size_of::<Counters>() as u32;
        if GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut c,
            std::mem::size_of::<Counters>() as u32,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let h = CreateToolhelp32Snapshot(2, 0);
        if h as isize == -1 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut e: Entry = std::mem::zeroed();
        e.size = std::mem::size_of::<Entry>() as u32;
        let mut valid = Process32FirstW(h, &mut e) != 0;
        let mut threads = None;
        while valid {
            if e.pid == std::process::id() {
                threads = Some(e.threads);
                break;
            }
            valid = Process32NextW(h, &mut e) != 0;
        }
        CloseHandle(h);
        Ok(
            json!({"working_set_mb":c.ws as f64/1048576.,"private_mb":c.private as f64/1048576.,"thread_count":threads.ok_or("Process missing from snapshot")?}),
        )
    }
}
#[cfg(not(windows))]
fn resources() -> StudioResult<Value> {
    Err("Windows live benchmark required".into())
}

struct Mjpeg {
    reader: BufReader<TcpStream>,
    line: String,
    jpeg: Vec<u8>,
}
impl Mjpeg {
    fn connect(url: &str) -> StudioResult<Self> {
        let addr = url
            .strip_prefix("http://")
            .and_then(|s| s.split('/').next())
            .ok_or("Invalid preview URL")?;
        let token = url
            .split_once("?token=")
            .map(|(_, s)| s.split('&').next().unwrap_or(""))
            .unwrap_or("");
        let mut socket = TcpStream::connect(addr).map_err(|e| e.to_string())?;
        socket.set_nodelay(true).map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        write!(
            socket,
            "GET /preview.mjpg HTTP/1.1\r\nHost: {addr}\r\nX-Studio-Token: {token}\r\nConnection: close\r\n\r\n"
        )
        .map_err(|e| e.to_string())?;
        let mut s = Self {
            reader: BufReader::with_capacity(65536, socket),
            line: String::with_capacity(256),
            jpeg: Vec::with_capacity(1024 * 1024),
        };
        if !s.line()?.starts_with("HTTP/1.1 200 OK") {
            return Err("MJPEG HTTP request failed".into());
        }
        while s.line()?.trim() != "" {}
        Ok(s)
    }
    fn line(&mut self) -> StudioResult<&str> {
        self.line.clear();
        let n = self
            .reader
            .by_ref()
            .take(4096)
            .read_line(&mut self.line)
            .map_err(|e| e.to_string())?;
        if n == 0 || n >= 4096 {
            return Err("Truncated or oversized MJPEG header".into());
        }
        Ok(&self.line)
    }
    fn frame(&mut self) -> StudioResult<bool> {
        loop {
            if self.line()?.trim() == "--frame" {
                break;
            }
        }
        let mut length = None;
        let mut non_black = false;
        loop {
            let line = self.line()?;
            if line.trim().is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length:") {
                length = v.trim().parse::<usize>().ok();
            }
            if let Some(v) = line.strip_prefix("X-Non-Black:") {
                non_black = v.trim() == "true";
            }
        }
        let length = length
            .filter(|n| *n > 4 && *n <= 4 * 1024 * 1024)
            .ok_or("Invalid MJPEG frame size")?;
        self.jpeg.resize(length, 0);
        self.reader
            .read_exact(&mut self.jpeg)
            .map_err(|e| e.to_string())?;
        if !self.jpeg.starts_with(&[255, 216, 255]) || !self.jpeg.ends_with(&[255, 217]) {
            return Err("Incomplete delivered JPEG".into());
        }
        Ok(non_black)
    }
}

pub fn benchmark_live() -> StudioResult<Value> {
    let start = Instant::now();
    let state = StudioState::production()?;
    let startup_ms = start.elapsed().as_secs_f64() * 1000.;
    let result = (|| {
        let bootstrap = serde_json::to_value(state.bootstrap()?).map_err(|e| e.to_string())?;
        if bootstrap["obs_live"] != true {
            return Err("Benchmark requires real libobs".into());
        }
        let startup_resources = resources()?;
        let url = bootstrap["preview_url"]
            .as_str()
            .ok_or("Missing preview URL")?;
        let mut stream = Mjpeg::connect(url)?;
        let cameras = bootstrap["connected_cameras"]
            .as_array()
            .ok_or("Missing camera inventory")?;
        let camera = cameras
            .iter()
            .find(|c| {
                c["name"]
                    .as_str()
                    .is_some_and(|s| s.to_lowercase().contains("c922 pro stream webcam"))
            })
            .or_else(|| cameras.iter().find(|c| c["kind"] == "monitor_capture"))
            .ok_or("No C922 or Display Capture available")?;
        state.select_camera(
            camera["device_id"]
                .as_str()
                .ok_or("Missing camera identifier")?
                .into(),
            camera["name"].as_str().unwrap_or("Display Capture").into(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if stream.frame()? {
                break;
            }
            if Instant::now() >= deadline {
                return Err("No non-black camera frame within five seconds".into());
            }
        }
        let begin = Instant::now();
        let mut prior = begin;
        let mut frames = 0u64;
        let mut non_black = 0u64;
        let mut gaps: Vec<f64> = Vec::with_capacity(500);
        let mut dropouts = 0;
        while begin.elapsed() < Duration::from_secs(15) {
            let nb = stream.frame()?;
            let now = Instant::now();
            let gap = now.duration_since(prior).as_secs_f64() * 1000.;
            prior = now;
            gaps.push(gap);
            if gap > 1000. {
                dropouts += 1;
            }
            frames += 1;
            if nb {
                non_black += 1;
            }
        }
        let seconds = begin.elapsed().as_secs_f64();
        let fps = frames as f64 / seconds;
        let health = state.live_preview_frame()?;
        let mut report = resources()?;
        let avg = health["avg_encode_ms"]
            .as_f64()
            .ok_or("Missing encoder metrics")?;
        // Strong Phase 5 acceptance thresholds, above the CLI's minimal floor.
        report["passed"] = json!(
            dropouts == 0
                && fps >= 20.
                && avg < 5.
                && non_black > 0
                && health["encode_errors"] == 0
        );
        report["startup_ms"] = json!(startup_ms);
        report["camera"] = camera.clone();
        report["duration_seconds"] = json!(seconds);
        report["delivered_frames"] = json!(frames);
        report["sustained_fps"] = json!(fps);
        report["avg_encode_ms"] = json!(avg);
        report["p95_encode_ms"] = health["p95_encode_ms"].clone();
        report["max_frame_gap_ms"] = json!(gaps.iter().copied().fold(0., f64::max));
        report["dropouts"] = json!(dropouts);
        report["non_black_frames"] = json!(non_black);
        report["startup_resources"] = startup_resources;
        report["avg_callback_us"] = health["avg_callback_us"].clone();
        report["max_callback_us"] = health["max_callback_us"].clone();
        report["encode_errors"] = health["encode_errors"].clone();
        report["obs_live"] = json!(true);
        report["clean_shutdown"] = json!(true);
        drop(stream);
        Ok(report)
    })();
    state.shutdown()?;
    result
}
