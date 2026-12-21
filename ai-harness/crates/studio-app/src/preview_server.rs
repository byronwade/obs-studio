//! A bounded, loopback-only MJPEG transport. The native owner disconnects the
//! callback and joins every HTTP worker before releasing libobs.
use libobs_sys as ffi;
use serde_json::{json, Value};
use std::{
    ffi::c_void,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Frames {
    jpeg: Arc<Vec<u8>>,
    frames_rendered: u64,
    non_black_frames: u64,
    last_non_black: Option<Instant>,
    last_frame: Option<Instant>,
    first_frame: Option<Instant>,
    metadata: Value,
}
struct Capture {
    frames: Arc<Mutex<Frames>>,
    format: ffi::video_format,
    width: usize,
    height: usize,
    last_encoded: Option<Instant>,
}

// OBS 33 maintains a render-mix reference count separately from video_t's
// subscriber list. Registering a no-copy native-format activation callback via
// its public API starts that mix; the BGRA subscriber carries our actual frames.
unsafe extern "C" fn activate_mix(_param: *mut c_void, _frame: *mut ffi::video_data) {}
use libobs_sys::video_frame_to_rgb as rgb;

unsafe extern "C" fn capture(param: *mut c_void, raw: *mut ffi::video_data) {
    // Never unwind through the C ABI or call OBS inside its video callback.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if param.is_null() || raw.is_null() {
            return;
        }
        let c = &mut *param.cast::<Capture>();
        let now = Instant::now();
        if c.last_encoded
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(30))
        {
            return;
        }
        c.last_encoded = Some(now);
        let Some(rgb) = rgb(&*raw, c.format, c.width, c.height) else {
            return;
        };
        let non_black = rgb
            .chunks_exact(3)
            .step_by(113)
            .filter(|p| p.iter().any(|v| *v > 16))
            .take(64)
            .count()
            >= 64;
        let Ok(jpeg) = ffi::encode_preview_jpeg(&rgb, c.width as u16, c.height as u16) else {
            return;
        };
        if let Ok(mut f) = c.frames.lock() {
            f.frames_rendered += 1;
            if f.first_frame.is_none() {
                f.first_frame = Some(now);
            }
            if non_black {
                f.non_black_frames += 1;
                f.last_non_black = Some(now);
            }
            f.last_frame = Some(now);
            f.jpeg = Arc::new(jpeg);
        }
    }));
}

fn health(frames: &Mutex<Frames>, url: &str) -> Value {
    let f = frames.lock().unwrap_or_else(|p| p.into_inner());
    let mut value = f.metadata.clone();
    if !value.is_object() {
        value = json!({});
    }
    value["preview_url"] = json!(url);
    value["frame_url"] = json!(url.replace("/preview.mjpg", "/frame.jpg"));
    value["frames_rendered"] = json!(f.frames_rendered);
    value["non_black_frames"] = json!(f.non_black_frames);
    value["fps"] = json!(f
        .first_frame
        .zip(f.last_frame)
        .map(|(a, b)| (f.frames_rendered.saturating_sub(1) as f64
            / b.duration_since(a).as_secs_f64().max(0.001))
        .min(30.))
        .unwrap_or(0.));
    value["has_non_black_frame"] = json!(
        f.last_non_black
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            && f.last_frame
                .is_some_and(|t| t.elapsed() < Duration::from_millis(750))
    );
    super::phase4::decorate_camera_status(&mut value);
    value
}

fn serve(mut stream: TcpStream, frames: Arc<Mutex<Frames>>, stop: Arc<AtomicBool>, url: String) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    let mut request = [0; 4096];
    let mut n = 0;
    while n < request.len() {
        match stream.read(&mut request[n..]) {
            Ok(0) => return,
            Ok(count) => n += count,
            Err(_) => return,
        }
        if request[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let request = String::from_utf8_lossy(&request[..n]);
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts
        .next()
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default();
    let headers = "Cache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nX-Content-Type-Options: nosniff\r\n";
    if method == "GET" && path == "/health" {
        let body = health(&frames, &url).to_string();
        let _ = write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
    } else if method == "GET" && path == "/frame.jpg" {
        let jpeg = frames
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .jpeg
            .clone();
        if jpeg.is_empty() {
            let _ = write!(stream, "HTTP/1.1 503 Service Unavailable\r\n{headers}Retry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        } else {
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", jpeg.len())
                .and_then(|_| stream.write_all(&jpeg));
        }
    } else if method == "GET" && path == "/preview.mjpg" {
        if write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n{headers}Connection: close\r\n\r\n").is_err() { return; }
        let mut previous = 0;
        while !stop.load(Ordering::Acquire) {
            let (seq, jpeg) = {
                let f = frames.lock().unwrap_or_else(|p| p.into_inner());
                (f.frames_rendered, f.jpeg.clone())
            };
            if seq != previous && !jpeg.is_empty() {
                if write!(
                    stream,
                    "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    jpeg.len()
                )
                .and_then(|_| stream.write_all(&jpeg))
                .and_then(|_| stream.write_all(b"\r\n"))
                .is_err()
                {
                    break;
                }
                previous = seq;
            }
            thread::sleep(Duration::from_millis(16));
        }
    } else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
}

pub struct PreviewServer {
    lib: Arc<ffi::ObsLibrary>,
    video: *mut ffi::video_t,
    capture: Box<Capture>,
    frames: Arc<Mutex<Frames>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    mix_active: bool,
    pub url: String,
}
impl PreviewServer {
    pub fn start(lib: Arc<ffi::ObsLibrary>, metadata: Value) -> Result<Self, String> {
        let video = unsafe { (lib.obs_get_video)() };
        if video.is_null() {
            return Err("OBS video is unavailable".into());
        }
        let info = unsafe {
            (lib.optional
                .video_output_get_info
                .ok_or("video_output_get_info unavailable")?)(video)
        };
        if info.is_null() {
            return Err("OBS video info unavailable".into());
        }
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let url = format!(
            "http://127.0.0.1:{}/preview.mjpg",
            listener.local_addr().map_err(|e| e.to_string())?.port()
        );
        let frames = Arc::new(Mutex::new(Frames {
            metadata,
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        // OBS performs its SIMD conversion and scaling before our callback.
        // This keeps network preview bounded at 720p while the program stays 1080p.
        let conversion = ffi::video_scale_info {
            format: ffi::VIDEO_FORMAT_BGRA,
            width: 1280,
            height: 720,
            range: ffi::VIDEO_RANGE_FULL,
            colorspace: ffi::VIDEO_CS_709,
        };
        let context = Box::new(Capture {
            frames: frames.clone(),
            format: ffi::VIDEO_FORMAT_BGRA,
            width: 1280,
            height: 720,
            last_encoded: None,
        });
        let mut server = Self {
            lib,
            video,
            capture: context,
            frames: frames.clone(),
            stop: stop.clone(),
            worker: None,
            mix_active: false,
            url: url.clone(),
        };
        let param = (&mut *server.capture as *mut Capture).cast();
        let connect = server
            .lib
            .optional
            .video_output_connect
            .ok_or("video_output_connect unavailable")?;
        if !unsafe { connect(video, &conversion, Some(capture), param) } {
            return Err("OBS raw video callback rejected".into());
        }
        unsafe {
            (server
                .lib
                .optional
                .obs_add_raw_video_callback
                .ok_or("obs_add_raw_video_callback unavailable")?)(
                std::ptr::null(),
                Some(activate_mix),
                param,
            );
        }
        server.mix_active = true;
        server.worker = Some(thread::spawn(move || {
            let active = Arc::new(AtomicUsize::new(0));
            let mut clients: Vec<JoinHandle<()>> = vec![];
            while !stop.load(Ordering::Acquire) {
                clients.retain_mut(|worker| if worker.is_finished() { false } else { true });
                match listener.accept() {
                    Ok((stream, _)) if active.load(Ordering::Acquire) < 8 => {
                        let frames = frames.clone();
                        let stop = stop.clone();
                        let url = url.clone();
                        let active = active.clone();
                        active.fetch_add(1, Ordering::AcqRel);
                        clients.push(thread::spawn(move || {
                            serve(stream, frames, stop, url);
                            active.fetch_sub(1, Ordering::AcqRel);
                        }));
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => break,
                }
            }
            for worker in clients {
                let _ = worker.join();
            }
        }));
        Ok(server)
    }
    pub fn status(&self) -> Value {
        health(&self.frames, &self.url)
    }
    pub fn update(&self, metadata: Value) {
        self.frames
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .metadata = metadata;
    }
    pub fn reset_camera(&self) {
        let mut f = self.frames.lock().unwrap_or_else(|p| p.into_inner());
        f.last_non_black = None;
        f.jpeg = Arc::new(vec![]);
    }
}
impl Drop for PreviewServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.mix_active {
            if let Some(remove) = self.lib.optional.obs_remove_raw_video_callback {
                unsafe {
                    remove(
                        Some(activate_mix),
                        (&mut *self.capture as *mut Capture).cast(),
                    );
                }
            }
        }
        if let Some(disconnect) = self.lib.optional.video_output_disconnect {
            unsafe {
                disconnect(
                    self.video,
                    Some(capture),
                    (&mut *self.capture as *mut Capture).cast(),
                );
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;
    #[test]
    fn jpeg_snapshot_serves_query_strings_headers_and_exact_latest_bytes() {
        let jpeg = ffi::encode_preview_jpeg(&vec![180; 16 * 16 * 3], 16, 16).unwrap();
        let frames = Arc::new(Mutex::new(Frames {
            jpeg: Arc::new(jpeg.clone()),
            ..Default::default()
        }));
        for (path, status) in [
            ("/frame.jpg?t=123", "200 OK"),
            ("/frame.jpg-extra", "404 Not Found"),
            ("/frame.jpg", "503 Service Unavailable"),
        ] {
            if status.starts_with("503") {
                frames.lock().unwrap().jpeg = Arc::new(vec![]);
            }
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let shared = frames.clone();
            let worker = thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                serve(
                    stream,
                    shared,
                    Arc::new(AtomicBool::new(false)),
                    "http://127.0.0.1:1/preview.mjpg".into(),
                );
            });
            let mut client = TcpStream::connect(address).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write!(client, "GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = vec![];
            client.read_to_end(&mut response).unwrap();
            worker.join().unwrap();
            assert!(response.starts_with(format!("HTTP/1.1 {status}").as_bytes()));
            if status.starts_with("200") {
                let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let headers = String::from_utf8_lossy(&response[..split]);
                for header in [
                    "Content-Type: image/jpeg",
                    "Cache-Control: no-store",
                    "Access-Control-Allow-Origin: *",
                ] {
                    assert!(headers.contains(header));
                }
                assert_eq!(response[split..], jpeg);
            }
        }
    }
    #[test]
    fn converts_real_plane_strides_and_rejects_invalid_frames() {
        let mut f: ffi::video_data = unsafe { std::mem::zeroed() };
        let mut bgra = vec![3, 20, 240, 255, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0];
        f.data[0] = bgra.as_mut_ptr();
        f.linesize[0] = 8;
        assert_eq!(
            unsafe { rgb(&f, ffi::VIDEO_FORMAT_BGRA, 1, 2) }.unwrap(),
            vec![240, 20, 3, 0, 0, 0]
        );
        let mut y = vec![16, 235, 9, 9, 16, 235, 9, 9];
        let mut uv = vec![128, 128, 9, 9];
        f.data[0] = y.as_mut_ptr();
        f.linesize[0] = 4;
        f.data[1] = uv.as_mut_ptr();
        f.linesize[1] = 4;
        let nv = unsafe { rgb(&f, ffi::VIDEO_FORMAT_NV12, 2, 2) }.unwrap();
        assert_eq!(&nv[..3], &[0, 0, 0]);
        assert!(nv[3..6].iter().all(|v| *v >= 254));
        let mut u = vec![128, 9];
        let mut v = vec![128, 9];
        f.data[1] = u.as_mut_ptr();
        f.data[2] = v.as_mut_ptr();
        f.linesize[1] = 2;
        f.linesize[2] = 2;
        assert_eq!(
            unsafe { rgb(&f, ffi::VIDEO_FORMAT_I420, 2, 2) }.unwrap(),
            nv
        );
        f.data[0] = ptr::null_mut();
        assert!(unsafe { rgb(&f, ffi::VIDEO_FORMAT_BGRA, 1, 1) }.is_none());
    }
}
