//! Pindah data iPhone <-> PC lewat Wi-Fi.
//! PC menjalankan server HTTP kecil; iPhone membuka halaman web (scan QR) di Safari.
//! Semua API dilindungi token acak yang ikut di dalam QR.
use eframe::egui::{Color32, ColorImage};
use serde_json::json;
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Method, Request, Response, StatusCode};

const PAGE: &str = include_str!("web/index.html");
const MAX_ACTIVITY: usize = 40;
const MAX_TEXT: u64 = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    FromPhone,
    ToPhone,
    Prepared,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AState {
    Running,
    Done,
    Failed,
}

#[derive(Clone)]
pub struct Activity {
    pub id: u64,
    pub name: String,
    pub kind: Kind,
    pub done: u64,
    pub total: Option<u64>,
    pub state: AState,
    pub time: String,
}

pub struct Shared {
    pub dir: Mutex<PathBuf>,
    pub token: Mutex<String>,
    pub device: Mutex<String>,
    pub pc_text: Mutex<String>,
    /// teks dari iPhone (jam, isi), terbaru di depan
    pub texts: Mutex<Vec<(String, String)>>,
    pub activity: Mutex<Vec<Activity>>,
    next: AtomicU64,
}

impl Shared {
    pub fn new(dir: PathBuf, device: String) -> Arc<Self> {
        Arc::new(Self {
            dir: Mutex::new(dir),
            token: Mutex::new(new_token()),
            device: Mutex::new(device),
            pc_text: Mutex::new(String::new()),
            texts: Mutex::new(Vec::new()),
            activity: Mutex::new(Vec::new()),
            next: AtomicU64::new(1),
        })
    }

    pub fn add(&self, name: &str, kind: Kind, total: Option<u64>) -> u64 {
        let id = self.next.fetch_add(1, SeqCst);
        let mut a = self.activity.lock().unwrap();
        a.insert(
            0,
            Activity {
                id,
                name: name.into(),
                kind,
                done: 0,
                total,
                state: AState::Running,
                time: chrono::Local::now().format("%H:%M").to_string(),
            },
        );
        a.truncate(MAX_ACTIVITY);
        id
    }

    pub fn update(&self, id: u64, f: impl FnOnce(&mut Activity)) {
        if let Some(a) = self.activity.lock().unwrap().iter_mut().find(|a| a.id == id) {
            f(a);
        }
    }

    fn dir(&self) -> PathBuf {
        self.dir.lock().unwrap().clone()
    }
}

pub struct Server {
    srv: Arc<tiny_http::Server>,
    pub url: String,
}

impl Server {
    pub fn start(shared: Arc<Shared>, port: u16) -> Result<Server, String> {
        fs::create_dir_all(shared.dir()).map_err(|e| format!("Folder tidak bisa dibuat: {e}"))?;
        *shared.token.lock().unwrap() = new_token();
        let mut last_err = String::new();
        for p in port..port.saturating_add(10) {
            match tiny_http::Server::http(("0.0.0.0", p)) {
                Ok(srv) => {
                    let srv = Arc::new(srv);
                    let s2 = srv.clone();
                    let sh = shared.clone();
                    thread::spawn(move || {
                        for rq in s2.incoming_requests() {
                            let sh = sh.clone();
                            thread::spawn(move || handle(rq, sh));
                        }
                    });
                    let url = format!(
                        "http://{}:{}/?k={}",
                        crate::config::local_ip(),
                        p,
                        shared.token.lock().unwrap()
                    );
                    return Ok(Server { srv, url });
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        Err(format!("Port {port}-{} tidak bisa dipakai: {last_err}", port.saturating_add(9)))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.srv.unblock();
    }
}

// ---------- HTTP ----------
fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("header valid")
}

fn json_resp(code: u16, v: serde_json::Value) -> Response<io::Cursor<Vec<u8>>> {
    Response::from_string(v.to_string())
        .with_status_code(code)
        .with_header(header("Content-Type", "application/json; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"))
}

fn handle(rq: Request, sh: Arc<Shared>) {
    let url = rq.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let q = parse_query(query);
    let authed = q.get("k").is_some_and(|k| *k == *sh.token.lock().unwrap());
    let method = rq.method().clone();
    let _ = match (&method, path) {
        (Method::Get, "/") => rq.respond(
            Response::from_string(PAGE)
                .with_header(header("Content-Type", "text/html; charset=utf-8"))
                .with_header(header("Cache-Control", "no-store")),
        ),
        (Method::Get, "/favicon.ico") => rq.respond(Response::empty(204)),
        _ if !authed => rq.respond(json_resp(403, json!({"error": "token salah, scan ulang QR di PC"}))),
        (Method::Get, "/api/state") => rq.respond(json_resp(200, state_json(&sh))),
        (Method::Post, "/api/upload") => {
            upload(rq, &sh, q.get("name").map(String::as_str).unwrap_or("file"));
            Ok(())
        }
        (Method::Post, "/api/text") => text_in(rq, &sh),
        (Method::Get, "/dl") => {
            download(rq, &sh, q.get("name").map(String::as_str).unwrap_or(""), q.contains_key("inline"));
            Ok(())
        }
        _ => rq.respond(json_resp(404, json!({"error": "tidak ditemukan"}))),
    };
}

fn state_json(sh: &Shared) -> serde_json::Value {
    let files: Vec<_> = list_files(&sh.dir())
        .into_iter()
        .map(|(n, size, _)| json!({"name": n, "size": size, "image": is_image(&n)}))
        .collect();
    json!({
        "device": *sh.device.lock().unwrap(),
        "text": *sh.pc_text.lock().unwrap(),
        "files": files,
    })
}

/// (nama, ukuran, waktu-ubah) file di folder, terbaru di depan.
pub fn list_files(dir: &Path) -> Vec<(String, u64, u64)> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let name = e.file_name().to_string_lossy().to_string();
            if !m.is_file() || name.ends_with(".part") || name.starts_with('.') {
                return None;
            }
            let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some((name, m.len(), t))
        })
        .collect();
    v.sort_by(|a, b| b.2.cmp(&a.2));
    v
}

fn upload(mut rq: Request, sh: &Shared, name: &str) {
    let total = rq.body_length().map(|n| n as u64);
    let dir = sh.dir();
    let fname = unique_name(&dir, &sanitize(name));
    let part = dir.join(format!("{fname}.part"));
    let id = sh.add(&fname, Kind::FromPhone, total);
    let res = receive(rq.as_reader(), &part, |n| sh.update(id, |a| a.done = n));
    match res {
        Ok(n) if total.map_or(true, |t| t == n) && fs::rename(&part, dir.join(&fname)).is_ok() => {
            sh.update(id, |a| a.state = AState::Done);
            let _ = rq.respond(json_resp(200, json!({"ok": true, "name": fname})));
        }
        _ => {
            let _ = fs::remove_file(&part);
            sh.update(id, |a| a.state = AState::Failed);
            let _ = rq.respond(json_resp(500, json!({"error": "upload gagal"})));
        }
    }
}

fn receive(r: &mut dyn Read, path: &Path, mut progress: impl FnMut(u64)) -> io::Result<u64> {
    let mut f = BufWriter::with_capacity(1 << 20, File::create(path)?);
    let mut buf = vec![0u8; 256 * 1024];
    let mut n = 0u64;
    loop {
        let k = r.read(&mut buf)?;
        if k == 0 {
            break;
        }
        f.write_all(&buf[..k])?;
        n += k as u64;
        progress(n);
    }
    f.flush()?;
    Ok(n)
}

fn text_in(mut rq: Request, sh: &Shared) -> io::Result<()> {
    let mut s = String::new();
    if rq.as_reader().take(MAX_TEXT).read_to_string(&mut s).is_err() || s.trim().is_empty() {
        return rq.respond(json_resp(400, json!({"error": "teks kosong"})));
    }
    let mut t = sh.texts.lock().unwrap();
    t.insert(0, (chrono::Local::now().format("%H:%M").to_string(), s));
    t.truncate(20);
    drop(t);
    rq.respond(json_resp(200, json!({"ok": true})))
}

struct Counting {
    inner: File,
    sh: Arc<Shared>,
    id: u64,
    n: u64,
    len: u64,
}

impl Read for Counting {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let k = self.inner.read(buf)?;
        self.n += k as u64;
        let (n, done) = (self.n, self.n >= self.len);
        self.sh.update(self.id, |a| {
            a.done = n;
            if done {
                a.state = AState::Done;
            }
        });
        Ok(k)
    }
}

fn download(rq: Request, sh: &Arc<Shared>, name: &str, inline: bool) {
    let dir = sh.dir();
    let ok_name = !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != "..";
    let path = dir.join(name);
    let file = ok_name.then(|| File::open(&path).ok()).flatten();
    let Some(file) = file.filter(|_| path.is_file()) else {
        let _ = rq.respond(json_resp(404, json!({"error": "file tidak ada"})));
        return;
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let id = sh.add(name, Kind::ToPhone, Some(len));
    let disp = format!(
        "{}; filename=\"{}\"; filename*=UTF-8''{}",
        if inline { "inline" } else { "attachment" },
        name.chars().map(|c| if c.is_ascii_graphic() && c != '"' || c == ' ' { c } else { '_' }).collect::<String>(),
        pct_encode(name)
    );
    let reader = Counting { inner: file, sh: sh.clone(), id, n: 0, len };
    let resp = Response::new(
        StatusCode(200),
        vec![header("Content-Type", mime(name)), header("Content-Disposition", &disp)],
        reader,
        Some(len as usize),
        None,
    )
    .with_chunked_threshold(usize::MAX); // kirim Content-Length supaya Safari bisa menampilkan progres
    let _ = rq.respond(resp);
    sh.update(id, |a| {
        if a.state == AState::Running && a.done < len {
            a.state = AState::Failed;
        } else {
            a.state = AState::Done;
        }
    });
}

/// Salin file dari PC ke folder berbagi supaya muncul di iPhone.
pub fn prepare_files(sh: Arc<Shared>, files: Vec<PathBuf>) {
    thread::spawn(move || {
        let dir = sh.dir();
        let _ = fs::create_dir_all(&dir);
        for src in files {
            let fname = unique_name(&dir, &sanitize(&src.file_name().unwrap_or_default().to_string_lossy()));
            let len = fs::metadata(&src).map(|m| m.len()).ok();
            let id = sh.add(&fname, Kind::Prepared, len);
            let ok = fs::copy(&src, dir.join(&fname)).is_ok();
            sh.update(id, |a| {
                a.done = len.unwrap_or(0);
                a.state = if ok { AState::Done } else { AState::Failed };
            });
        }
    });
}

// ---------- utilitas ----------
fn new_token() -> String {
    const CH: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut s = String::new();
    for i in 0..2u8 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos());
        h.write_u8(i);
        let mut v = h.finish();
        for _ in 0..6 {
            s.push(CH[(v % CH.len() as u64) as usize] as char);
            v /= CH.len() as u64;
        }
    }
    s
}

pub fn sanitize(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut s: String = base
        .chars()
        .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
        .take(180)
        .collect();
    s = s.trim().trim_matches('.').trim().to_string();
    if s.is_empty() {
        s = "file".into();
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "LPT1", "LPT2"].contains(&stem.as_str()) {
        s = format!("_{s}");
    }
    s
}

fn unique_name(dir: &Path, name: &str) -> String {
    let taken = |n: &str| dir.join(n).exists() || dir.join(format!("{n}.part")).exists();
    if !taken(name) {
        return name.into();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..)
        .map(|i| format!("{stem} ({i}){ext}"))
        .find(|n| !taken(n))
        .unwrap()
}

fn parse_query(q: &str) -> HashMap<String, String> {
    q.split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect()
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pct_encode(s: &str) -> String {
    s.bytes()
        .map(|c| match c {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (c as char).to_string(),
            _ => format!("%{c:02X}"),
        })
        .collect()
}

fn ext(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn is_image(name: &str) -> bool {
    matches!(ext(name).as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif")
}

fn mime(name: &str) -> &'static str {
    match ext(name).as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" | "heif" => "image/heic",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=utf-8",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Gambar QR (piksel 1:1, pakai TextureOptions::NEAREST saat ditampilkan).
pub fn qr_image(text: &str) -> Option<ColorImage> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let w = code.width();
    let q = 2;
    let size = w + 2 * q;
    let colors = code.to_colors();
    let mut px = vec![Color32::WHITE; size * size];
    for y in 0..w {
        for x in 0..w {
            if colors[y * w + x] == qrcode::Color::Dark {
                px[(y + q) * size + x + q] = Color32::from_rgb(12, 12, 24);
            }
        }
    }
    Some(ColorImage { size: [size, size], pixels: px })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize("../../etc/passwd"), "passwd");
        assert_eq!(sanitize("C:\\x\\foto?.jpg"), "foto.jpg");
        assert_eq!(sanitize("..."), "file");
        assert_eq!(sanitize("con.txt"), "_con.txt");
    }

    #[test]
    fn pct_roundtrip() {
        let s = "Foto liburan (1) ä.jpg";
        assert_eq!(pct_decode(&pct_encode(s)), s);
        assert_eq!(pct_decode("a%2"), "a%2");
        assert_eq!(pct_decode("a+b%20c"), "a b c");
    }

    fn http(port: u16, req: &[u8]) -> (u16, Vec<u8>) {
        use std::net::TcpStream;
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(req).unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&out[..split]).to_string();
        let code = head[9..12].parse().unwrap();
        (code, out[split + 4..].to_vec())
    }

    #[test]
    fn server_end_to_end() {
        let d = std::env::temp_dir().join(format!("am-srv-{}", new_token()));
        let sh = Shared::new(d.clone(), "PC-Tes".into());
        let srv = Server::start(sh.clone(), 18765).unwrap();
        let port: u16 = srv.url.split(':').nth(2).unwrap().split('/').next().unwrap().parse().unwrap();
        let k = sh.token.lock().unwrap().clone();
        let close = "Connection: close\r\n";

        let (c, body) = http(port, format!("GET / HTTP/1.1\r\nHost: x\r\n{close}\r\n").as_bytes());
        assert_eq!(c, 200);
        assert!(String::from_utf8_lossy(&body).contains("AirMirror"));

        let (c, _) = http(port, format!("GET /api/state?k=salah HTTP/1.1\r\nHost: x\r\n{close}\r\n").as_bytes());
        assert_eq!(c, 403);

        let data = vec![7u8; 300_000];
        let mut req = format!(
            "POST /api/upload?k={k}&name=..%2F..%2Ffoto%20liburan.jpg HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n{close}\r\n",
            data.len()
        )
        .into_bytes();
        req.extend_from_slice(&data);
        let (c, _) = http(port, &req);
        assert_eq!(c, 200);
        assert_eq!(fs::read(d.join("foto liburan.jpg")).unwrap(), data);

        let (c, body) = http(port, format!("GET /api/state?k={k} HTTP/1.1\r\nHost: x\r\n{close}\r\n").as_bytes());
        assert_eq!(c, 200);
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["files"][0]["name"], "foto liburan.jpg");
        assert_eq!(v["device"], "PC-Tes");

        let (c, body) = http(
            port,
            format!("GET /dl?k={k}&name=foto%20liburan.jpg HTTP/1.1\r\nHost: x\r\n{close}\r\n").as_bytes(),
        );
        assert_eq!(c, 200);
        assert_eq!(body, data);

        let (c, _) = http(port, format!("GET /dl?k={k}&name=..%5Csecret HTTP/1.1\r\nHost: x\r\n{close}\r\n").as_bytes());
        assert_eq!(c, 404);

        let mut req = format!("POST /api/text?k={k} HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n{close}\r\n").into_bytes();
        req.extend_from_slice(b"halo!");
        assert_eq!(http(port, &req).0, 200);
        assert_eq!(sh.texts.lock().unwrap()[0].1, "halo!");

        let acts = sh.activity.lock().unwrap().clone();
        assert!(acts.iter().any(|a| a.kind == Kind::FromPhone && a.state == AState::Done));
        assert!(acts.iter().any(|a| a.kind == Kind::ToPhone && a.state == AState::Done));
        drop(srv);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn unique() {
        let d = std::env::temp_dir().join(format!("am-test-{}", new_token()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a.jpg"), b"x").unwrap();
        assert_eq!(unique_name(&d, "a.jpg"), "a (1).jpg");
        assert_eq!(unique_name(&d, "b.jpg"), "b.jpg");
        fs::remove_dir_all(&d).unwrap();
    }
}
