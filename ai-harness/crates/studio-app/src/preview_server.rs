//! Bounded loopback MJPEG. The OBS callback only samples/copies into a single
//! latest-frame slot; encoding and all socket IO run outside the video thread.
use libobs_sys as ffi;
use serde_json::{json, Value};
use std::{
    ffi::c_void,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Condvar, Mutex, Weak,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
const MAX_HTTP_CLIENTS: usize = 6;
const PW: usize = 960;
const PH: usize = 540;
struct Frames {
    jpeg: Arc<Vec<u8>>,
    jpeg_seq: u64,
    metadata: Value,
    encode_us: [u64; 120],
    encode_count: usize,
    encode_total: u64,
    encode_errors: u64,
    generation: u64,
    non_black: bool,
}
impl Default for Frames {
    fn default() -> Self {
        Self {
            jpeg: Arc::new(vec![]),
            jpeg_seq: 0,
            metadata: Value::Null,
            encode_us: [0; 120],
            encode_count: 0,
            encode_total: 0,
            encode_errors: 0,
            generation: 0,
            non_black: false,
        }
    }
}
struct Staging {
    rgb: Vec<u8>,
    raw_seq: u64,
    generation: u64,
    non_black: bool,
}
struct Shared {
    staging: Mutex<Staging>,
    raw_ready: Condvar,
    frames: Mutex<Frames>,
    jpeg_ready: Condvar,
    streams: Mutex<Vec<Weak<TcpStream>>>,
    stop: AtomicBool,
    active_clients: AtomicUsize,
    http_clients: AtomicUsize,
    snapshot_at: AtomicU64,
    raw_frames: AtomicU64,
    non_black: AtomicU64,
    last_frame: AtomicU64,
    last_non_black: AtomicU64,
    first_frame: AtomicU64,
    mean_luma: AtomicU64,
    picture_signature: AtomicU64,
    picture_changed_at: AtomicU64,
    raw_layout: [AtomicU64; 5],
    callback_us: AtomicU64,
    callback_max_us: AtomicU64,
    generation: AtomicU64,
    origin: Instant,
    width: usize,
    height: usize,
    token: String,
}
impl Shared {
    fn new(metadata: Value, width: usize, height: usize) -> Self {
        Self {
            token: uuid::Uuid::new_v4().to_string(),
            staging: Mutex::new(Staging {
                rgb: vec![0; width * height * 3],
                raw_seq: 0,
                generation: 0,
                non_black: false,
            }),
            raw_ready: Condvar::new(),
            frames: Mutex::new(Frames {
                metadata,
                ..Default::default()
            }),
            jpeg_ready: Condvar::new(),
            streams: Mutex::new(Vec::with_capacity(MAX_HTTP_CLIENTS)),
            stop: AtomicBool::new(false),
            active_clients: AtomicUsize::new(0),
            http_clients: AtomicUsize::new(0),
            snapshot_at: AtomicU64::new(0),
            raw_frames: AtomicU64::new(0),
            non_black: AtomicU64::new(0),
            last_frame: AtomicU64::new(0),
            last_non_black: AtomicU64::new(0),
            first_frame: AtomicU64::new(0),
            mean_luma: AtomicU64::new(f64::NAN.to_bits()),
            picture_signature: AtomicU64::new(0),
            picture_changed_at: AtomicU64::new(0),
            raw_layout: std::array::from_fn(|_| AtomicU64::new(0)),
            callback_us: AtomicU64::new(0),
            callback_max_us: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            origin: Instant::now(),
            width,
            height,
        }
    }
    fn now(&self) -> u64 {
        self.origin.elapsed().as_millis() as u64 + 1
    }
    fn demand(&self) -> bool {
        let request = self.snapshot_at.load(Ordering::Relaxed);
        self.active_clients.load(Ordering::Relaxed) > 0
            || (request > 0 && self.now().saturating_sub(request) < 2000)
    }
    fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        // Cancel in-flight reads/writes, including a slow reader making partial
        // progress inside write_all. Socket timeouts alone are per operation.
        {
            let streams = self.streams.lock().unwrap_or_else(|p| p.into_inner());
            for stream in streams.iter().filter_map(Weak::upgrade) {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
        // Synchronize the predicate change with both condvars to avoid lost wakeups.
        {
            let _g = self.staging.lock().unwrap_or_else(|p| p.into_inner());
            self.raw_ready.notify_all();
        }
        {
            let _g = self.frames.lock().unwrap_or_else(|p| p.into_inner());
            self.jpeg_ready.notify_all();
        }
    }
}
struct CallbackTimer<'a> {
    shared: &'a Shared,
    start: Instant,
}
impl Drop for CallbackTimer<'_> {
    fn drop(&mut self) {
        let us = self.start.elapsed().as_micros() as u64;
        self.shared.callback_us.fetch_add(us, Ordering::Relaxed);
        self.shared.callback_max_us.fetch_max(us, Ordering::Relaxed);
    }
}
struct Capture {
    shared: Arc<Shared>,
    format: ffi::video_format,
    width: usize,
    height: usize,
}
unsafe extern "C" fn activate_mix(_: *mut c_void, _: *mut ffi::video_data) {}
unsafe extern "C" fn capture(param: *mut c_void, raw: *mut ffi::video_data) {
    if param.is_null() || raw.is_null() {
        return;
    }
    let c = &*param.cast::<Capture>();
    let s = &c.shared;
    let _timer = CallbackTimer {
        shared: s,
        start: Instant::now(),
    };
    if s.stop.load(Ordering::Relaxed) {
        return;
    }
    let now = s.now();
    if s.raw_frames.fetch_add(1, Ordering::Relaxed) == 0 {
        for i in 0..4 {
            s.raw_layout[i].store((*raw).linesize[i] as u64, Ordering::Relaxed);
        }
        s.raw_layout[4].store(
            (0..8).fold(0, |mask, i| {
                mask | ((!(*raw).data[i].is_null()) as u64) << i
            }),
            Ordering::Relaxed,
        );
    }
    let _ = s
        .first_frame
        .compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
    s.last_frame.store(now, Ordering::Relaxed);
    if let Some((luma, signature)) = ffi::video_frame_watchdog(&*raw, c.format, c.width, c.height) {
        s.mean_luma.store(luma.to_bits(), Ordering::Relaxed);
        if s.picture_signature.swap(signature, Ordering::Relaxed) != signature {
            s.picture_changed_at.store(now, Ordering::Relaxed);
        }
    }
    let non_black = ffi::video_frame_non_black(&*raw, c.format, c.width, c.height);
    if non_black {
        s.non_black.fetch_add(1, Ordering::Relaxed);
        s.last_non_black.store(now, Ordering::Relaxed);
    }
    if !s.demand() {
        return;
    }
    // Never block behind the encoder. One slot, overwritten when unconsumed.
    let Ok(mut slot) = s.staging.try_lock() else {
        return;
    };
    if !ffi::video_frame_to_bgr_into(
        &*raw,
        c.format,
        c.width,
        c.height,
        s.width,
        s.height,
        &mut slot.rgb,
    ) {
        return;
    }
    slot.raw_seq = slot.raw_seq.wrapping_add(1);
    slot.generation = s.generation.load(Ordering::Relaxed);
    slot.non_black = non_black;
    s.raw_ready.notify_one();
}
fn encode(s: Arc<Shared>) {
    let mut rgb = vec![0; s.width * s.height * 3];
    // JPEG is typically 40-120 KiB, not a full uncompressed RGB frame.
    let mut scratch = Vec::with_capacity(128 * 1024);
    let mut previous = 0;
    loop {
        let mut slot = s.staging.lock().unwrap_or_else(|p| p.into_inner());
        while slot.raw_seq == previous && !s.stop.load(Ordering::Acquire) {
            slot = s.raw_ready.wait(slot).unwrap_or_else(|p| p.into_inner());
        }
        if s.stop.load(Ordering::Acquire) {
            break;
        }
        previous = slot.raw_seq;
        let generation = slot.generation;
        let non_black = slot.non_black;
        std::mem::swap(&mut rgb, &mut slot.rgb);
        drop(slot);
        if !s.demand() {
            continue;
        }
        let start = Instant::now();
        let result =
            ffi::encode_preview_bgr_jpeg_into(&rgb, s.width as u16, s.height as u16, &mut scratch);
        let elapsed = start.elapsed().as_micros() as u64;
        let mut f = s.frames.lock().unwrap_or_else(|p| p.into_inner());
        if result.is_err() {
            f.encode_errors += 1;
            continue;
        }
        if generation != f.generation {
            continue;
        }
        let index = f.encode_count % 120;
        f.encode_total = f.encode_total.saturating_sub(f.encode_us[index]) + elapsed;
        f.encode_us[index] = elapsed;
        f.encode_count += 1;
        // Publish an immutable snapshot. Reclaim its buffer when no HTTP worker
        // holds it; otherwise the scratch fallback remains bounded by six clients.
        let old = std::mem::replace(&mut f.jpeg, Arc::new(std::mem::take(&mut scratch)));
        scratch = Arc::try_unwrap(old).unwrap_or_else(|_| Vec::with_capacity(128 * 1024));
        f.non_black = non_black;
        f.jpeg_seq = f.jpeg_seq.wrapping_add(1);
        s.jpeg_ready.notify_all();
    }
}
fn health(s: &Shared, url: &str) -> Value {
    let f = s.frames.lock().unwrap_or_else(|p| p.into_inner());
    let mut v = f.metadata.clone();
    if !v.is_object() {
        v = json!({});
    }
    let frames = s.raw_frames.load(Ordering::Relaxed);
    let first = s.first_frame.load(Ordering::Relaxed);
    let last = s.last_frame.load(Ordering::Relaxed);
    let nb = s.last_non_black.load(Ordering::Relaxed);
    let now = s.now();
    v["preview_url"] = json!(url);
    v["frame_url"] = json!(url.replace("/preview.mjpg", "/frame.jpg"));
    v["frames_rendered"] = json!(frames);
    let luma = f64::from_bits(s.mean_luma.load(Ordering::Relaxed));
    v["watchdog_mean_luma"] = if luma.is_finite() && last > 0 {
        json!(luma)
    } else {
        Value::Null
    };
    let changed = s.picture_changed_at.load(Ordering::Relaxed);
    v["watchdog_picture_frozen"] = if changed > 0 && last > 0 {
        json!(now.saturating_sub(changed) > 1500)
    } else {
        Value::Null
    };
    v["non_black_frames"] = json!(s.non_black.load(Ordering::Relaxed));
    v["fps"] = json!(if frames > 1 {
        (frames - 1) as f64 * 1000. / last.saturating_sub(first).max(1) as f64
    } else {
        0.
    });
    v["frame_age_ms"] = if last > 0 {
        json!(now.saturating_sub(last))
    } else {
        Value::Null
    };
    v["has_non_black_frame"] = json!(
        nb > 0 && now.saturating_sub(nb) < 6000 && last > 0 && now.saturating_sub(last) < 6000
    );
    v["avg_callback_us"] =
        json!(s.callback_us.load(Ordering::Relaxed) as f64 / frames.max(1) as f64);
    v["max_callback_us"] = json!(s.callback_max_us.load(Ordering::Relaxed));
    v["raw_layout"] = json!(s
        .raw_layout
        .iter()
        .map(|a| a.load(Ordering::Relaxed))
        .collect::<Vec<_>>());
    v["jpeg_seq"] = json!(f.jpeg_seq);
    v["encoded_frames"] = json!(f.encode_count);
    v["avg_encode_ms"] = json!(f.encode_total as f64 / f.encode_count.clamp(1, 120) as f64 / 1000.);
    let mut samples = f.encode_us;
    let n = f.encode_count.min(120);
    samples[..n].sort_unstable();
    v["p95_encode_ms"] = json!(if n > 0 {
        samples[(n * 95).div_ceil(100) - 1] as f64 / 1000.
    } else {
        0.
    });
    v["encode_errors"] = json!(f.encode_errors);
    v["active_clients"] = json!(s.active_clients.load(Ordering::Relaxed));
    if v["independent_view"] != true {
        super::phase4::decorate_camera_status(&mut v);
    }
    v
}
struct CountGuard<'a>(&'a AtomicUsize);
impl Drop for CountGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
fn configure(stream: &TcpStream) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
}
fn serve(stream: TcpStream, s: Arc<Shared>, url: String) {
    let owner = Arc::new(stream);
    {
        let mut streams = s.streams.lock().unwrap_or_else(|p| p.into_inner());
        if s.stop.load(Ordering::Acquire) {
            return;
        }
        streams.retain(|stream| stream.strong_count() > 0);
        streams.push(Arc::downgrade(&owner));
    }
    let mut stream = &*owner;
    configure(stream);
    let mut request = [0; 4096];
    let mut n = 0;
    while n < request.len() && !s.stop.load(Ordering::Acquire) {
        match stream.read(&mut request[n..]) {
            Ok(0) | Err(_) => return,
            Ok(count) => n += count,
        }
        if request[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    if s.stop.load(Ordering::Acquire) {
        return;
    }
    let request = String::from_utf8_lossy(&request[..n]);
    let port = stream.local_addr().map(|a| a.port()).unwrap_or(0);
    if let Err(status) = crate::security::validate_headers(&request, port, true) {
        let reason = if status == 413 {
            "Payload Too Large"
        } else if status == 400 {
            "Bad Request"
        } else {
            "Forbidden"
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        return;
    }
    let supplied = crate::security::header(&request, "x-studio-token")
        .ok()
        .flatten()
        .or_else(|| {
            request
                .lines()
                .next()?
                .split_whitespace()
                .nth(1)?
                .split_once('?')?
                .1
                .split('&')
                .find_map(|s| s.strip_prefix("token="))
        });
    if !supplied.is_some_and(|v| crate::security::token_equal(v, &s.token)) {
        let _ = stream.write_all(
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default();
    let headers="Cache-Control: no-store\r\nCross-Origin-Resource-Policy: cross-origin\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n";
    if method == "GET" && path == "/health" {
        let body = health(&s, &url).to_string();
        let _=write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
    } else if method == "GET" && path == "/frame.jpg" {
        s.snapshot_at.store(s.now(), Ordering::Relaxed);
        let mut f = s.frames.lock().unwrap_or_else(|p| p.into_inner());
        if f.jpeg.is_empty() {
            let (next, _) = s
                .jpeg_ready
                .wait_timeout_while(f, Duration::from_secs(1), |f| {
                    f.jpeg.is_empty() && !s.stop.load(Ordering::Acquire)
                })
                .unwrap_or_else(|p| p.into_inner());
            f = next;
        }
        let jpeg = f.jpeg.clone();
        drop(f);
        if jpeg.is_empty() {
            let _=write!(stream,"HTTP/1.1 503 Service Unavailable\r\n{headers}Retry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        } else {
            let _=write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",jpeg.len()).and_then(|_|stream.write_all(&jpeg));
        }
    } else if method == "GET" && path == "/preview.mjpg" {
        s.active_clients.fetch_add(1, Ordering::AcqRel);
        let _active = CountGuard(&s.active_clients);
        if write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n{headers}Connection: close\r\n\r\n").is_err(){return;}
        let mut previous = 0;
        while !s.stop.load(Ordering::Acquire) {
            let f = s.frames.lock().unwrap_or_else(|p| p.into_inner());
            let (f, _) = s
                .jpeg_ready
                .wait_timeout_while(f, Duration::from_secs(1), |f| {
                    (f.jpeg_seq == previous || f.jpeg.is_empty()) && !s.stop.load(Ordering::Acquire)
                })
                .unwrap_or_else(|p| p.into_inner());
            if s.stop.load(Ordering::Acquire) {
                break;
            }
            if f.jpeg_seq == previous || f.jpeg.is_empty() {
                drop(f);
                // Detect a disconnected viewer even when OBS has stopped producing.
                let mut b = [0];
                let _ = stream.set_nonblocking(true);
                let closed = match stream.peek(&mut b) {
                    Ok(0) => true,
                    Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
                    _ => false,
                };
                let _ = stream.set_nonblocking(false);
                if closed {
                    break;
                }
                continue;
            }
            previous = f.jpeg_seq;
            let jpeg = f.jpeg.clone();
            let non_black = f.non_black;
            drop(f);
            if write!(stream,"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nX-Frame-Seq: {previous}\r\nX-Non-Black: {non_black}\r\n\r\n",jpeg.len()).and_then(|_|stream.write_all(&jpeg)).and_then(|_|stream.write_all(b"\r\n")).is_err(){break;}
        }
    } else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
}
fn accept(listener: TcpListener, s: Arc<Shared>, url: String) {
    let mut clients: Vec<JoinHandle<()>> = vec![];
    while !s.stop.load(Ordering::Acquire) {
        let mut i = 0;
        while i < clients.len() {
            if clients[i].is_finished() {
                let _ = clients.swap_remove(i).join();
            } else {
                i += 1;
            }
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                configure(&stream);
                if s.http_clients.load(Ordering::Acquire) >= MAX_HTTP_CLIENTS {
                    let _=stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                s.http_clients.fetch_add(1, Ordering::AcqRel);
                let shared = s.clone();
                let url = url.clone();
                let worker = thread::Builder::new()
                    .name("preview-http".into())
                    .spawn(move || {
                        let _count = CountGuard(&shared.http_clients);
                        serve(stream, shared.clone(), url);
                    });
                match worker {
                    Ok(w) => clients.push(w),
                    Err(_) => {
                        // Failed spawn never leaves an occupied client slot.
                        s.http_clients.fetch_sub(1, Ordering::AcqRel);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(_) => break,
        }
    }
    for worker in clients {
        let _ = worker.join();
    }
}

pub struct PreviewServer {
    lib: Arc<ffi::ObsLibrary>,
    video: *mut ffi::video_t,
    capture: Box<Capture>,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    encoder: Option<JoinHandle<()>>,
    mix_active: bool,
    connected: bool,
    pub url: String,
}
impl PreviewServer {
    fn start_video(
        lib: Arc<ffi::ObsLibrary>,
        metadata: Value,
        video: *mut ffi::video_t,
        program: bool,
    ) -> Result<Self, String> {
        if video.is_null() {
            return Err("OBS video is unavailable".into());
        }
        let info = unsafe {
            (lib.optional
                .video_output_get_info
                .ok_or("video info unavailable")?)(video)
        };
        if info.is_null() {
            return Err("OBS video info unavailable".into());
        }
        let connect = lib
            .optional
            .video_output_connect
            .ok_or("video_output_connect unavailable")?;
        let add = lib
            .optional
            .obs_add_raw_video_callback
            .ok_or("obs_add_raw_video_callback unavailable")?;
        // Resolve cleanup symbols before registering callbacks.
        lib.optional
            .video_output_disconnect
            .ok_or("video_output_disconnect unavailable")?;
        lib.optional
            .obs_remove_raw_video_callback
            .ok_or("obs_remove_raw_video_callback unavailable")?;
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let url = format!(
            "http://127.0.0.1:{}/preview.mjpg",
            listener.local_addr().map_err(|e| e.to_string())?.port()
        );
        let (w, h, format) = unsafe {
            (
                (*info).width as usize,
                (*info).height as usize,
                (*info).format,
            )
        };
        let scale = (w.div_ceil(PW)).max(h.div_ceil(PH)).max(1);
        let (dw, dh) = ((w / scale).max(1), (h / scale).max(1));
        // HDR/P010/I444 are valid program formats. For those formats only, ask
        // OBS for a bounded BGRA preview instead of silently producing no JPEG.
        let native = matches!(
            format,
            ffi::VIDEO_FORMAT_NV12
                | ffi::VIDEO_FORMAT_I420
                | ffi::VIDEO_FORMAT_BGRA
                | ffi::VIDEO_FORMAT_RGBA
                | ffi::VIDEO_FORMAT_YUY2
                | ffi::VIDEO_FORMAT_UYVY
        );
        let conversion = ffi::video_scale_info {
            format: ffi::VIDEO_FORMAT_BGRA,
            width: dw as u32,
            height: dh as u32,
            range: ffi::VIDEO_RANGE_FULL,
            colorspace: ffi::VIDEO_CS_709,
        };
        let mut metadata = metadata;
        metadata["raw_format"] = json!(format);
        metadata["raw_width"] = json!(w);
        metadata["raw_height"] = json!(h);
        let shared = Arc::new(Shared::new(metadata, dw, dh));
        let url = format!("{url}?token={}", shared.token);
        let mut server = Self {
            lib,
            video,
            capture: Box::new(Capture {
                shared: shared.clone(),
                format: if native {
                    format
                } else {
                    ffi::VIDEO_FORMAT_BGRA
                },
                width: if native { w } else { dw },
                height: if native { h } else { dh },
            }),
            shared: shared.clone(),
            worker: None,
            encoder: None,
            mix_active: false,
            connected: false,
            url: url.clone(),
        };
        let param = (&mut *server.capture as *mut Capture).cast();
        let s = shared.clone();
        server.encoder = Some(
            thread::Builder::new()
                .name("preview-jpeg".into())
                .spawn(move || encode(s))
                .map_err(|e| e.to_string())?,
        );
        // Subscribe in native format: OBS needs no extra BGRA scaler/converter.
        if !unsafe {
            connect(
                video,
                if native {
                    std::ptr::null()
                } else {
                    &conversion
                },
                Some(capture),
                param,
            )
        } {
            return Err("OBS raw video callback rejected".into());
        }
        server.connected = true;
        if program {
            unsafe {
                add(std::ptr::null(), Some(activate_mix), param);
            }
            server.mix_active = true;
        }
        server.worker = Some(
            thread::Builder::new()
                .name("preview-listener".into())
                .spawn(move || accept(listener, shared, url))
                .map_err(|e| e.to_string())?,
        );
        Ok(server)
    }
    pub fn status(&self) -> Value {
        health(&self.shared, &self.url)
    }
    pub fn frame_age(&self) -> Option<Duration> {
        let t = self.shared.last_frame.load(Ordering::Relaxed);
        (t > 0).then(|| Duration::from_millis(self.shared.now().saturating_sub(t)))
    }
    pub fn update(&self, metadata: Value) {
        self.shared
            .frames
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .metadata = metadata;
    }
    pub fn reset_camera(&self) {
        let s = &self.shared;
        let mut f = s.frames.lock().unwrap_or_else(|p| p.into_inner());
        f.generation += 1;
        s.generation.store(f.generation, Ordering::Relaxed);
        s.last_non_black.store(0, Ordering::Relaxed);
        s.last_frame.store(0, Ordering::Relaxed);
        f.jpeg = Arc::new(vec![]);
    }
}

pub struct ProgramPreview {
    inner: ScenePreview,
    source: usize,
}
impl ProgramPreview {
    pub fn start(lib: Arc<ffi::ObsLibrary>, metadata: Value) -> Result<Self, String> {
        let get = lib
            .optional
            .obs_get_output_source
            .ok_or("Program source unavailable")?;
        let source = unsafe { get(0) };
        if source.is_null() {
            return Err("Program source unavailable".into());
        }
        let name = unsafe {
            std::ffi::CStr::from_ptr((lib
                .optional
                .obs_source_get_name
                .ok_or("Program name unavailable")?)(source))
        }
        .to_string_lossy()
        .into_owned();
        unsafe { (lib.obs_source_release)(source) };
        let inner = ScenePreview::start(lib, &name)?;
        let mut program = Self { inner, source: 0 };
        program.update(metadata);
        program.sync_output()?;
        Ok(program)
    }
    pub fn sync_output(&mut self) -> Result<(), String> {
        let lib = self.inner.lib.clone();
        let source = unsafe {
            (lib.optional
                .obs_get_output_source
                .ok_or("Program source unavailable")?)(0)
        };
        if source.is_null() {
            return Err("Program source unavailable".into());
        }
        if source as usize != self.source {
            self.inner.select_source(source)?;
            self.source = source as usize;
            self.reset_camera();
        }
        unsafe { (lib.obs_source_release)(source) };
        Ok(())
    }
}
impl std::ops::Deref for ProgramPreview {
    type Target = PreviewServer;
    fn deref(&self) -> &Self::Target {
        self.inner
            .server
            .as_ref()
            .expect("Initialized Program view")
    }
}

/// An independent OBS view, retained and destroyed on the OBS owner thread.
pub struct ScenePreview {
    activation: *mut ffi::obs_output_t,
    server: Option<PreviewServer>,
    lib: Arc<ffi::ObsLibrary>,
    view: *mut ffi::obs_view_t,
    name: String,
    added: bool,
    scaled_scene: *mut ffi::obs_scene_t,
    scaled_item: *mut ffi::obs_sceneitem_t,
    scale: [f32; 2],
}
impl ScenePreview {
    pub fn start(lib: Arc<ffi::ObsLibrary>, name: &str) -> Result<Self, String> {
        let create = lib
            .optional
            .obs_view_create
            .ok_or("OBS views unavailable")?;
        lib.optional
            .obs_view_destroy
            .ok_or("OBS view cleanup unavailable")?;
        lib.optional
            .obs_view_remove
            .ok_or("OBS view cleanup unavailable")?;
        let mut preview = Self {
            activation: std::ptr::null_mut(),
            server: None,
            view: unsafe { create() },
            lib,
            name: String::new(),
            added: false,
            scaled_scene: std::ptr::null_mut(),
            scaled_item: std::ptr::null_mut(),
            scale: [1., 1.],
        };
        if preview.view.is_null() {
            return Err("OBS preview view allocation failed".into());
        }
        // Scale on the GPU before readback. The recording canvas and output
        // remain full resolution; only monitor views use this bounded mix.
        let mut info: ffi::obs_video_info = unsafe { std::mem::zeroed() };
        if !unsafe {
            (preview
                .lib
                .optional
                .obs_get_video_info
                .ok_or("Video configuration unavailable")?)(&mut info)
        } {
            return Err("Video configuration unavailable".into());
        }
        let scale = (info.base_width as usize)
            .div_ceil(PW)
            .max((info.base_height as usize).div_ceil(PH))
            .max(1) as u32;
        let width = (info.base_width / scale).max(2) & !1;
        let height = (info.base_height / scale).max(2) & !1;
        preview.scale = [
            width as f32 / info.base_width as f32,
            height as f32 / info.base_height as f32,
        ];
        info.base_width = width;
        info.base_height = height;
        info.output_width = width;
        info.output_height = height;
        preview.select(name)?;
        let video = unsafe {
            (preview
                .lib
                .optional
                .obs_view_add2
                .ok_or("Scaled OBS views unavailable")?)(preview.view, &mut info)
        };
        if video.is_null() {
            return Err("OBS preview video unavailable".into());
        }
        preview.added = true;
        // video_output_connect alone does not activate an OBS mix. A private
        // raw-only output asks OBS to render this view without encoding or IO.
        register_view_output(preview.lib.clone())?;
        preview.activation = unsafe {
            (preview.lib.obs_output_create)(
                c"logiccut_preview_raw".as_ptr(),
                c"LogicCut preview activation".as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if preview.activation.is_null() {
            return Err("Preview activation allocation failed".into());
        }
        unsafe {
            (preview
                .lib
                .optional
                .obs_output_set_media
                .ok_or("Preview media binding unavailable")?)(
                preview.activation,
                video,
                std::ptr::null_mut(),
            );
        }
        if !unsafe { (preview.lib.obs_output_start)(preview.activation) } {
            return Err("Preview mix activation failed".into());
        }
        preview.server = Some(PreviewServer::start_video(
            preview.lib.clone(),
            json!({"scene":name,"independent_view":true}),
            video,
            false,
        )?);
        Ok(preview)
    }
    pub fn select(&mut self, name: &str) -> Result<(), String> {
        if self.name == name {
            return Ok(());
        }
        let get = self
            .lib
            .optional
            .obs_get_source_by_name
            .ok_or("OBS scene lookup unavailable")?;
        let name_c = std::ffi::CString::new(name).map_err(|_| "Invalid preview scene")?;
        let source = unsafe { get(name_c.as_ptr()) };
        if source.is_null() {
            return Err("Preview scene is unavailable".into());
        }
        let result = self.select_source(source);
        unsafe {
            (self.lib.obs_source_release)(source);
        }
        result?;
        self.name = name.into();
        if let Some(server) = &self.server {
            server.reset_camera();
        }
        Ok(())
    }
    fn select_source(&mut self, source: *mut ffi::obs_source_t) -> Result<(), String> {
        let create = self
            .lib
            .optional
            .obs_scene_create_private
            .ok_or("Private preview scenes unavailable")?;
        let remove = self
            .lib
            .optional
            .obs_sceneitem_remove
            .ok_or("Preview item cleanup unavailable")?;
        let set = self
            .lib
            .optional
            .obs_view_set_source
            .ok_or("Preview selection unavailable")?;
        unsafe {
            if self.scaled_scene.is_null() {
                self.scaled_scene = create(c"LogicCut monitor canvas".as_ptr());
            }
            if self.scaled_scene.is_null() {
                return Err("Monitor canvas allocation failed".into());
            }
            if !self.scaled_item.is_null() {
                remove(self.scaled_item);
                self.scaled_item = std::ptr::null_mut();
            }
            let item = (self.lib.obs_scene_add)(self.scaled_scene, source);
            if item.is_null() {
                return Err("Monitor source unavailable".into());
            }
            self.scaled_item = item;
            let mut scale: ffi::vec2 = std::mem::zeroed();
            std::ptr::copy_nonoverlapping(
                self.scale.as_ptr(),
                (&mut scale as *mut ffi::vec2).cast::<f32>(),
                2,
            );
            (self.lib.obs_sceneitem_set_scale)(item, &scale);
            set(
                self.view,
                0,
                (self.lib.obs_scene_get_source)(self.scaled_scene),
            );
        }
        Ok(())
    }
    pub fn status(&self) -> Value {
        let mut value = self
            .server
            .as_ref()
            .map(|s| s.status())
            .unwrap_or(json!({}));
        value["scene"] = json!(self.name);
        value["independent_view"] = json!(true);
        value
    }
}
impl Drop for ScenePreview {
    fn drop(&mut self) {
        self.server.take();
        unsafe {
            if !self.activation.is_null() {
                (self.lib.obs_output_force_stop)(self.activation);
                (self.lib.obs_output_release)(self.activation);
                (self.lib.obs_wait_for_destroy_queue)();
            }
            if self.added {
                if let Some(remove) = self.lib.optional.obs_view_remove {
                    remove(self.view);
                }
            }
            if !self.view.is_null() {
                if let Some(destroy) = self.lib.optional.obs_view_destroy {
                    destroy(self.view);
                }
            }
            if !self.scaled_scene.is_null() {
                (self.lib.obs_scene_release)(self.scaled_scene);
                (self.lib.obs_wait_for_destroy_queue)();
            }
        }
    }
}

static VIEW_LIBRARY: Mutex<Weak<ffi::ObsLibrary>> = Mutex::new(Weak::new());
struct ViewOutput {
    lib: Arc<ffi::ObsLibrary>,
    output: *mut ffi::obs_output_t,
}
unsafe extern "C" fn view_name(_: *mut c_void) -> *const std::ffi::c_char {
    c"LogicCut private raw preview".as_ptr()
}
unsafe extern "C" fn view_create(
    _: *mut ffi::obs_data_t,
    output: *mut ffi::obs_output_t,
) -> *mut c_void {
    match VIEW_LIBRARY.lock().ok().and_then(|v| v.upgrade()) {
        Some(lib) => Box::into_raw(Box::new(ViewOutput { lib, output })).cast(),
        None => std::ptr::null_mut(),
    }
}
unsafe extern "C" fn view_destroy(data: *mut c_void) {
    if !data.is_null() {
        drop(Box::from_raw(data.cast::<ViewOutput>()));
    }
}
unsafe extern "C" fn view_start(data: *mut c_void) -> bool {
    let view = &*data.cast::<ViewOutput>();
    (view.lib.optional.obs_output_begin_data_capture.unwrap())(view.output, 0)
}
unsafe extern "C" fn view_stop(data: *mut c_void, _: u64) {
    let view = &*data.cast::<ViewOutput>();
    (view.lib.optional.obs_output_end_data_capture.unwrap())(view.output);
}
fn register_view_output(lib: Arc<ffi::ObsLibrary>) -> Result<(), String> {
    lib.optional
        .obs_output_begin_data_capture
        .ok_or("Raw output capture unavailable")?;
    lib.optional
        .obs_output_end_data_capture
        .ok_or("Raw output cleanup unavailable")?;
    *VIEW_LIBRARY
        .lock()
        .map_err(|_| "Preview registry unavailable")? = Arc::downgrade(&lib);
    let enumerate = lib
        .optional
        .obs_enum_output_types
        .ok_or("Output inventory unavailable")?;
    let mut index = 0;
    loop {
        let mut id = std::ptr::null();
        if !unsafe { enumerate(index, &mut id) } {
            break;
        }
        if !id.is_null()
            && unsafe { std::ffi::CStr::from_ptr(id) }.to_bytes() == b"logiccut_preview_raw"
        {
            return Ok(());
        }
        index += 1;
    }
    let mut info: ffi::obs_output_info = unsafe { std::mem::zeroed() };
    info.id = c"logiccut_preview_raw".as_ptr();
    info.flags = ffi::OBS_OUTPUT_VIDEO;
    info.get_name = Some(view_name);
    info.create = Some(view_create);
    info.destroy = Some(view_destroy);
    info.start = Some(view_start);
    info.stop = Some(view_stop);
    info.raw_video = Some(activate_mix);
    unsafe {
        (lib.optional
            .obs_register_output_s
            .ok_or("Output registration unavailable")?)(&info, std::mem::size_of_val(&info));
    }
    Ok(())
}
impl Drop for PreviewServer {
    fn drop(&mut self) {
        self.shared.shutdown();
        let param = (&mut *self.capture as *mut Capture).cast();
        if self.mix_active {
            if let Some(remove) = self.lib.optional.obs_remove_raw_video_callback {
                unsafe {
                    remove(Some(activate_mix), param);
                }
            }
        }
        if self.connected {
            if let Some(disconnect) = self.lib.optional.video_output_disconnect {
                unsafe {
                    disconnect(self.video, Some(capture), param);
                }
            }
        }
        if let Some(w) = self.encoder.take() {
            let _ = w.join();
        }
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    thread_local! {static ALLOCS:Cell<Option<usize>>=const{Cell::new(None)};}
    struct CountingAllocator;
    unsafe impl GlobalAlloc for CountingAllocator {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            ALLOCS.with(|c| {
                if let Some(n) = c.get() {
                    c.set(Some(n + 1));
                }
            });
            System.alloc(l)
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            System.dealloc(p, l)
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            ALLOCS.with(|c| {
                if let Some(n) = c.get() {
                    c.set(Some(n + 1));
                }
            });
            System.realloc(p, l, n)
        }
    }
    #[global_allocator]
    static ALLOCATOR: CountingAllocator = CountingAllocator;
    #[test]
    fn independent_scene_health_does_not_require_a_camera_source() {
        let s = Shared::new(json!({"independent_view":true}), 16, 16);
        s.raw_frames.store(10, Ordering::Relaxed);
        s.last_frame.store(1, Ordering::Relaxed);
        s.last_non_black.store(1, Ordering::Relaxed);
        let result = health(&s, "http://127.0.0.1:1/preview.mjpg");
        assert_eq!(result["has_non_black_frame"], true);
    }
    #[test]
    fn callback_is_idle_without_allocating_and_latest_slot_overwrites() {
        let s = Arc::new(Shared::new(json!({}), 16, 16));
        let mut c = Capture {
            shared: s.clone(),
            format: ffi::VIDEO_FORMAT_BGRA,
            width: 32,
            height: 32,
        };
        let mut data = vec![180; 32 * 32 * 4];
        let mut raw: ffi::video_data = unsafe { std::mem::zeroed() };
        raw.data[0] = data.as_mut_ptr();
        raw.linesize[0] = 128;
        let param = (&mut c as *mut Capture).cast();
        let p = s.staging.lock().unwrap().rgb.as_ptr();
        ALLOCS.with(|c| c.set(Some(0)));
        for _ in 0..10 {
            unsafe {
                capture(param, &mut raw);
            }
        }
        let idle_allocs = ALLOCS.with(|c| c.replace(None).unwrap());
        assert_eq!(idle_allocs, 0);
        assert_eq!(s.raw_frames.load(Ordering::Relaxed), 10);
        assert_eq!(s.staging.lock().unwrap().raw_seq, 0);
        s.active_clients.store(1, Ordering::Relaxed);
        ALLOCS.with(|c| c.set(Some(0)));
        for _ in 0..5 {
            unsafe {
                capture(param, &mut raw);
            }
        }
        let active_allocs = ALLOCS.with(|c| c.replace(None).unwrap());
        assert_eq!(active_allocs, 0);
        let slot = s.staging.lock().unwrap();
        assert_eq!(slot.raw_seq, 5);
        assert_eq!(slot.rgb.as_ptr(), p);
        // Held staging mutex must never stall the OBS callback.
        let start = Instant::now();
        unsafe {
            capture(param, &mut raw);
        }
        assert!(start.elapsed() < Duration::from_millis(10));
        drop(slot);
    }
    #[test]
    fn encoder_wakes_once_publishes_latest_and_joins_on_shutdown() {
        let s = Arc::new(Shared::new(json!({}), 16, 16));
        s.active_clients.store(1, Ordering::Relaxed);
        {
            let mut slot = s.staging.lock().unwrap();
            slot.rgb.fill(160);
            slot.raw_seq = 8;
        }
        let shared = s.clone();
        let w = thread::spawn(move || encode(shared));
        let f = s.frames.lock().unwrap();
        let (f, timeout) = s
            .jpeg_ready
            .wait_timeout_while(f, Duration::from_secs(2), |f| f.jpeg_seq == 0)
            .unwrap();
        assert!(!timeout.timed_out());
        assert_eq!(f.jpeg_seq, 1);
        assert!(f.jpeg.starts_with(&[255, 216]));
        drop(f);
        s.shutdown();
        w.join().unwrap();
        assert_eq!(s.frames.lock().unwrap().encode_count, 1);
    }
    #[test]
    fn snapshot_headers_query_routing_and_disconnect_cleanup() {
        let s = Arc::new(Shared::new(json!({}), 16, 16));
        let jpeg = ffi::encode_preview_jpeg(&vec![180; 768], 16, 16).unwrap();
        s.frames.lock().unwrap().jpeg = Arc::new(jpeg.clone());
        for (path, status) in [
            ("/frame.jpg?t=123", "200 OK"),
            ("/frame.jpg-extra", "404 Not Found"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let shared = s.clone();
            let token = s.token.clone();
            let w = thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                serve(stream, shared, "http://localhost/preview.mjpg".into());
            });
            let mut client = TcpStream::connect(addr).unwrap();
            write!(
                client,
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Studio-Token: {token}\r\n\r\n",
                addr.port()
            )
            .unwrap();
            let mut response = vec![];
            client.read_to_end(&mut response).unwrap();
            w.join().unwrap();
            assert!(response.starts_with(format!("HTTP/1.1 {status}").as_bytes()));
            if status == "200 OK" {
                assert!(response.ends_with(&jpeg));
            }
        }
    }
    #[test]
    fn http_limit_and_shutdown_release_every_client() {
        let s = Arc::new(Shared::new(json!({}), 16, 16));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let shared = s.clone();
        let w =
            thread::spawn(move || accept(listener, shared, "http://localhost/preview.mjpg".into()));
        let mut clients = vec![];
        for _ in 0..MAX_HTTP_CLIENTS {
            let mut c = TcpStream::connect(addr).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            write!(
                c,
                "GET /preview.mjpg HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Studio-Token: {}\r\n\r\n",
                addr.port(),
                s.token
            )
            .unwrap();
            let mut b = [0; 17];
            c.read_exact(&mut b).unwrap();
            assert_eq!(&b, b"HTTP/1.1 200 OK\r\n");
            clients.push(c);
        }
        let mut excess = TcpStream::connect(addr).unwrap();
        excess
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut response = String::new();
        excess.read_to_string(&mut response).unwrap();
        assert!(response.contains("503"));
        assert_eq!(s.active_clients.load(Ordering::Relaxed), MAX_HTTP_CLIENTS);
        s.shutdown();
        w.join().unwrap();
        assert_eq!(s.http_clients.load(Ordering::Relaxed), 0);
        assert_eq!(s.active_clients.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn idle_mjpeg_worker_exits_after_the_viewer_disconnects() {
        let s = Arc::new(Shared::new(json!({}), 16, 16));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shared = s.clone();
        let worker = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            serve(socket, shared, "http://localhost/preview.mjpg".into());
        });
        let mut viewer = TcpStream::connect(address).unwrap();
        viewer
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(
            viewer,
            "GET /preview.mjpg HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Studio-Token: {}\r\n\r\n",
            address.port(),
            s.token
        )
        .unwrap();
        let mut header = [0; 17];
        viewer.read_exact(&mut header).unwrap();
        drop(viewer);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !worker.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            worker.is_finished(),
            "Disconnected viewer leaked an idle HTTP worker"
        );
        worker.join().unwrap();
        assert_eq!(s.active_clients.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn shutdown_cancels_a_client_that_drips_an_unfinished_request() {
        let s = Arc::new(Shared::new(json!({}), 16, 16));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let shared = s.clone();
        let server =
            thread::spawn(move || accept(listener, shared, "http://localhost/preview.mjpg".into()));
        let mut client = TcpStream::connect(address).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let finished = stop.clone();
        let writer = thread::spawn(move || {
            while !finished.load(Ordering::Acquire) {
                if client.write_all(b"G").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while s.http_clients.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let start = Instant::now();
        s.shutdown();
        while !server.is_finished() && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(5));
        }
        let prompt = server.is_finished();
        stop.store(true, Ordering::Release);
        writer.join().unwrap();
        server.join().unwrap();
        assert!(
            prompt,
            "A partial-request client kept the preview server alive"
        );
        assert_eq!(s.http_clients.load(Ordering::Acquire), 0);
    }
}
