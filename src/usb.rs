//! Mode kabel USB lewat go-ios (`tools\ios.exe`):
//! - deteksi iPhone yang dicolok,
//! - ambil foto & video (folder DCIM) ke PC,
//! - kirim file ke app iPhone yang mendukung berbagi file (muncul di app Files),
//! - menjalankan WebDriverAgent untuk kontrol tanpa ESP32 dan stream layar lewat kabel.
//! Butuh driver Apple (iTunes versi web dari apple.com).
use crate::config;
use crate::mirror::here;
use crate::transfer::{self, AState, Kind};
use crate::wda;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;

pub fn tools_dir() -> Option<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_default();
    [here().join("tools"), cwd.join("tools"), cwd.join("dist").join("tools")]
        .into_iter()
        .find(|d| d.join("ios.exe").is_file())
}

pub fn ios_exe() -> Option<PathBuf> {
    tools_dir().map(|d| d.join("ios.exe"))
}

fn ios(args: &[&str]) -> Result<Command, String> {
    let exe = ios_exe().ok_or("go-ios (tools\\ios.exe) tidak ditemukan di sebelah AirMirror.exe.")?;
    let mut c = Command::new(exe);
    c.args(args).stdin(Stdio::null()).creation_flags(NO_WINDOW);
    Ok(c)
}

/// Batas waktu per perintah go-ios supaya AirMirror tidak pernah menunggu selamanya.
fn timeout_for(args: &[&str]) -> Duration {
    match args.first().copied() {
        Some("image") => Duration::from_secs(240), // bisa mengunduh developer image
        Some("fsync") => Duration::from_secs(1800), // file video besar
        Some("list") | Some("devicename") | Some("tunnel") => Duration::from_secs(10),
        _ => Duration::from_secs(45),
    }
}

/// Jalankan go-ios sampai selesai (dengan batas waktu); hasil stdout atau pesan error yang bisa dibaca.
fn run(args: &[&str]) -> Result<String, String> {
    let mut child = ios(args)?
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Gagal menjalankan go-ios: {e}"))?;
    let read = |r: Option<Box<dyn std::io::Read + Send>>| {
        thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut s);
            }
            String::from_utf8_lossy(&s).to_string()
        })
    };
    let out = read(child.stdout.take().map(|s| Box::new(s) as _));
    let err = read(child.stderr.take().map(|s| Box::new(s) as _));
    let limit = timeout_for(args);
    let t0 = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if t0.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(30)),
            Err(_) => break None,
        }
    };
    let (so, se) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    match status {
        Some(st) if st.success() => Ok(so),
        Some(_) => Err(friendly(&se, &so)),
        None => Err(format!("go-ios tidak merespons dalam {} detik (ios {}).", limit.as_secs(), args.first().unwrap_or(&""))),
    }
}

/// Ambil pesan error terakhir dari log JSON go-ios dan terjemahkan yang umum.
pub fn friendly(stderr: &str, stdout: &str) -> String {
    let mut msg = String::new();
    for line in stderr.lines().chain(stdout.lines()).filter(|l| !l.trim().is_empty()) {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            let lvl = v["level"].as_str().unwrap_or("");
            if lvl.eq_ignore_ascii_case("error") || lvl.eq_ignore_ascii_case("fatal") || msg.is_empty() {
                let m = v["msg"].as_str().unwrap_or("");
                let e = v["err"].as_str().or_else(|| v["error"].as_str()).unwrap_or("");
                msg = if e.is_empty() { m.to_string() } else { format!("{m}: {e}") };
            }
        } else {
            msg = line.trim().to_string();
        }
    }
    let low = msg.to_lowercase();
    if low.contains("usbmuxd") || low.contains("27015") || low.contains("refused") {
        return "Driver iPhone belum ada. Pasang iTunes versi web dari apple.com (bukan Microsoft Store), lalu colok ulang kabel.".into();
    }
    let hint = if low.contains("pair") || low.contains("trust") || low.contains("passwordprotected") {
        " Buka kunci iPhone dan ketuk \"Percayai\" (Trust) saat diminta."
    } else if low.contains("developer mode") || low.contains("devmode") {
        " Nyalakan Developer Mode: Settings > Privacy & Security > Developer Mode."
    } else if low.contains("no device") || low.contains("device not found") {
        " iPhone tidak terdeteksi. Colok kabel dan buka kunci iPhone."
    } else {
        ""
    };
    let msg = if msg.is_empty() { "go-ios gagal tanpa pesan.".to_string() } else { msg };
    format!("{}{hint}", msg.chars().take(300).collect::<String>())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub udid: String,
    pub name: String,
    pub model: String,
    pub version: String,
    pub usb: bool,
}

impl Device {
    pub fn major(&self) -> u32 {
        self.version.split('.').next().and_then(|s| s.parse().ok()).unwrap_or(0)
    }
    fn arg(&self) -> String {
        format!("--udid={}", self.udid)
    }
}

pub fn parse_devices(json: &str) -> Vec<Device> {
    let v: Value = serde_json::from_str(json.trim()).unwrap_or(Value::Null);
    v["deviceList"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|d| Device {
                    udid: d["Udid"].as_str().unwrap_or("").into(),
                    name: String::new(),
                    model: d["ProductType"].as_str().unwrap_or("").into(),
                    version: d["ProductVersion"].as_str().unwrap_or("").into(),
                    usb: d["ConnectionType"].as_str().map_or(true, |c| c.eq_ignore_ascii_case("usb")),
                })
                .filter(|d| !d.udid.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Ubah output `ios fsync tree` menjadi daftar path file lengkap.
/// Di Windows go-ios mencetak semua entri tanpa indentasi ("|-100APPLE/", "|-IMG_0001.HEIC"),
/// jadi file dianggap milik folder terakhir yang muncul (cukup untuk struktur DCIM/xxxAPPLE/file).
/// Kalau indentasi "|  " ada (Linux/macOS), dipakai sebagai kedalaman.
pub fn parse_tree(text: &str, root: &str) -> Vec<String> {
    let root = root.trim_end_matches('/');
    let lines: Vec<(usize, &str)> = text
        .lines()
        .filter_map(|l| {
            let l = l.trim_end_matches('\r');
            let mut depth = 0;
            let mut rest = l;
            while let Some(r) = rest.strip_prefix("|  ") {
                depth += 1;
                rest = r;
            }
            rest.strip_prefix("|-").filter(|n| !n.is_empty()).map(|n| (depth, n))
        })
        .collect();
    let indented = lines.iter().any(|(d, _)| *d > 0);
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    // pada mode indentasi, level pertama berisi entri root (depth sesuai jumlah '/' di root)
    let base = lines.iter().map(|(d, _)| *d).min().unwrap_or(0);
    for (depth, name) in lines {
        let is_dir = name.ends_with('/');
        let name = name.trim_end_matches('/');
        if name.starts_with('.') {
            continue;
        }
        if indented {
            stack.truncate(depth - base);
        } else if is_dir {
            stack.clear();
        }
        let parent = if stack.is_empty() { root.to_string() } else { format!("{root}/{}", stack.join("/")) };
        if is_dir {
            stack.push(name.to_string());
        } else {
            out.push(format!("{parent}/{name}"));
        }
    }
    out
}

/// (bundle id, nama) dari output `ios apps --list` / `--filesharing`.
pub fn parse_apps(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.starts_with('{') || l.is_empty() {
                return None;
            }
            let mut parts: Vec<&str> = l.split(' ').collect();
            if parts.len() < 2 {
                return None;
            }
            let id = parts.remove(0).to_string();
            if parts.len() > 1 {
                parts.pop(); // versi
            }
            let name = parts.join(" ");
            Some((id.clone(), if name.is_empty() { id } else { name }))
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WdaState {
    Off,
    Starting,
    Running,
}

#[derive(Default)]
pub struct Shared {
    pub devices: Mutex<Vec<Device>>,
    pub list_error: Mutex<String>,
    pub apps: Mutex<Vec<(String, String)>>,
    pub apps_loading: AtomicBool,
    pub importing: AtomicBool,
    pub pushing: AtomicBool,
    pub cancel: AtomicBool,
    pub progress: Mutex<String>,
    pub wda: Mutex<Option<WdaState>>,
    pub wda_step: Mutex<String>,
    pub alert: Mutex<Option<(String, String)>>,
    pub gallery: Mutex<Vec<Item>>,
    pub gallery_loading: AtomicBool,
    pub gallery_msg: Mutex<String>,
    pub gallery_rev: AtomicU64,
    pub opening: AtomicBool,
    procs: Mutex<Vec<Child>>,
    stop: AtomicBool,
}

impl Shared {
    fn alert(&self, t: &str, m: impl Into<String>) {
        *self.alert.lock().unwrap() = Some((t.into(), m.into()));
    }
    pub fn device(&self) -> Option<Device> {
        let d = self.devices.lock().unwrap();
        d.iter().find(|d| d.usb).or(d.first()).cloned()
    }
    pub fn wda_state(&self) -> WdaState {
        self.wda.lock().unwrap().unwrap_or(WdaState::Off)
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        kill_all(&mut self.procs.lock().unwrap());
    }
}

fn kill_all(v: &mut Vec<Child>) {
    for c in v.iter_mut() {
        let _ = c.kill();
        let _ = c.wait();
    }
    v.clear();
}

pub struct Usb {
    pub sh: Arc<Shared>,
}

impl Usb {
    /// Mulai thread yang memantau iPhone yang dicolok (tiap 3 detik).
    pub fn new() -> Self {
        let sh = Arc::new(Shared::default());
        let s2 = sh.clone();
        thread::spawn(move || {
            let mut names: BTreeMap<String, String> = BTreeMap::new();
            while !s2.stop.load(SeqCst) {
                if ios_exe().is_some() {
                    match run(&["list", "--details"]) {
                        Ok(out) => {
                            let mut devs = parse_devices(&out);
                            for d in devs.iter_mut() {
                                let n = names.entry(d.udid.clone()).or_insert_with(|| {
                                    run(&["devicename", &d.arg()])
                                        .ok()
                                        .and_then(|o| serde_json::from_str::<Value>(o.trim()).ok())
                                        .and_then(|v| v["devicename"].as_str().map(str::to_string))
                                        .unwrap_or_default()
                                });
                                d.name = if n.is_empty() { "iPhone".into() } else { n.clone() };
                            }
                            s2.list_error.lock().unwrap().clear();
                            *s2.devices.lock().unwrap() = devs;
                        }
                        Err(e) => {
                            *s2.list_error.lock().unwrap() = e;
                            s2.devices.lock().unwrap().clear();
                        }
                    }
                } else {
                    *s2.list_error.lock().unwrap() = "go-ios (tools\\ios.exe) tidak ditemukan.".into();
                }
                for _ in 0..30 {
                    if s2.stop.load(SeqCst) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });
        Self { sh }
    }

    pub fn shutdown(&self) {
        self.sh.stop.store(true, SeqCst);
        self.stop_wda();
    }

    // ---------- galeri (pilih sendiri) ----------
    /// Baca daftar foto & video lalu thumbnail-nya (bertahap, folder terbaru dulu).
    pub fn load_gallery(&self, dest: PathBuf) {
        let sh = self.sh.clone();
        if sh.gallery_loading.swap(true, SeqCst) {
            return;
        }
        thread::spawn(move || {
            if let Err(e) = load_gallery(&sh, &dest) {
                *sh.gallery_msg.lock().unwrap() = e;
            }
            sh.gallery_loading.store(false, SeqCst);
            sh.gallery_rev.fetch_add(1, SeqCst);
        });
    }

    /// Ambil file asli (ke cache, atau pakai salinan di PC kalau sudah ada) lalu buka di app Windows.
    pub fn open_original(&self, item: Item, dest: PathBuf) {
        let sh = self.sh.clone();
        if sh.opening.swap(true, SeqCst) {
            return;
        }
        thread::spawn(move || {
            let r = (|| -> Result<PathBuf, String> {
                let on_pc = dest.join(&item.dir).join(&item.name);
                if fs::metadata(&on_pc).map(|m| m.len() > 0).unwrap_or(false) {
                    return Ok(on_pc);
                }
                let d = sh.device().ok_or("Tidak ada iPhone tersambung lewat kabel.")?;
                let cache = config::cfg_dir().join("preview").join(transfer::sanitize(&d.udid)).join(&item.dir);
                let local = cache.join(&item.name);
                if !fs::metadata(&local).map(|m| m.len() > 0).unwrap_or(false) {
                    fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
                    let src = format!("--srcPath={}", item.remote);
                    let dst = format!("--dstPath={}", cache.display());
                    run(&["fsync", "pull", &src, &dst, &d.arg()])?;
                }
                Ok(local)
            })();
            match r {
                Ok(p) => {
                    let _ = Command::new("explorer").arg(&p).spawn();
                }
                Err(e) => sh.alert("Preview", e),
            }
            sh.opening.store(false, SeqCst);
        });
    }

    // ---------- foto & video ----------
    /// `only` = path iPhone yang dipilih (None = semua yang belum ada di PC).
    pub fn import_photos(&self, dest: PathBuf, xfer: Arc<transfer::Shared>, only: Option<Vec<String>>) {
        let sh = self.sh.clone();
        if sh.importing.swap(true, SeqCst) {
            return;
        }
        sh.cancel.store(false, SeqCst);
        thread::spawn(move || {
            let r = import_photos(&sh, &dest, &xfer, only);
            sh.importing.store(false, SeqCst);
            match r {
                Ok((0, _)) => sh.alert("Foto & video", "Semua foto dan video sudah ada di PC."),
                Ok((n, bytes)) => sh.alert(
                    "Foto & video",
                    format!("{n} file ({}) disalin ke\n{}", config::fmt_bytes(bytes), dest.display()),
                ),
                Err(e) => sh.alert("Foto & video", e),
            }
            sh.progress.lock().unwrap().clear();
        });
    }

    pub fn load_apps(&self) {
        let sh = self.sh.clone();
        if sh.apps_loading.swap(true, SeqCst) {
            return;
        }
        thread::spawn(move || {
            let r = sh
                .device()
                .ok_or("Tidak ada iPhone tersambung lewat kabel.".to_string())
                .and_then(|d| run(&["apps", "--filesharing", &d.arg()]));
            match r {
                Ok(out) => {
                    let mut apps = parse_apps(&out);
                    apps.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
                    if apps.is_empty() {
                        sh.alert("Kirim ke app", "Tidak ada app yang mendukung berbagi file. Pasang misalnya VLC atau Documents dari App Store.");
                    }
                    *sh.apps.lock().unwrap() = apps;
                }
                Err(e) => sh.alert("Kirim ke app", e),
            }
            sh.apps_loading.store(false, SeqCst);
        });
    }

    pub fn push_files(&self, app: String, files: Vec<PathBuf>, xfer: Arc<transfer::Shared>) {
        let sh = self.sh.clone();
        if sh.pushing.swap(true, SeqCst) {
            return;
        }
        thread::spawn(move || {
            let Some(d) = sh.device() else {
                sh.alert("Kirim ke app", "Tidak ada iPhone tersambung lewat kabel.");
                sh.pushing.store(false, SeqCst);
                return;
            };
            let mut ok = 0;
            let mut last_err = String::new();
            for f in &files {
                let name = f.file_name().unwrap_or_default().to_string_lossy().to_string();
                let len = fs::metadata(f).map(|m| m.len()).ok();
                let id = xfer.add(&format!("{name} (USB)"), Kind::ToPhone, len);
                *sh.progress.lock().unwrap() = format!("Mengirim {name}...");
                let src = format!("--srcPath={}", f.display());
                let r = run(&["fsync", &format!("--app={app}"), "push", &src, "--dstPath=/Documents", &d.arg()]);
                xfer.update(id, |a| {
                    a.done = len.unwrap_or(0);
                    a.state = if r.is_ok() { AState::Done } else { AState::Failed };
                });
                match r {
                    Ok(_) => ok += 1,
                    Err(e) => last_err = e,
                }
            }
            sh.progress.lock().unwrap().clear();
            sh.pushing.store(false, SeqCst);
            if last_err.is_empty() {
                sh.alert("Kirim ke app", format!("{ok} file terkirim. Buka app Files > Di iPhone saya > nama app."));
            } else {
                sh.alert("Kirim ke app", format!("{ok}/{} file terkirim. Error terakhir: {last_err}", files.len()));
            }
        });
    }

    pub fn reveal_devmode(&self) {
        let sh = self.sh.clone();
        thread::spawn(move || match sh.device() {
            None => sh.alert("Developer Mode", "Tidak ada iPhone tersambung lewat kabel."),
            Some(d) => match run(&["devmode", "reveal", &d.arg()]) {
                Ok(_) => sh.alert(
                    "Developer Mode",
                    "Menu Developer Mode sudah dimunculkan. Di iPhone buka Settings > Privacy & Security > Developer Mode, nyalakan, lalu restart iPhone.",
                ),
                Err(e) => sh.alert("Developer Mode", e),
            },
        });
    }

    // ---------- WebDriverAgent ----------
    pub fn start_wda(&self) {
        let sh = self.sh.clone();
        {
            let mut w = sh.wda.lock().unwrap();
            if matches!(*w, Some(WdaState::Starting | WdaState::Running)) {
                return;
            }
            *w = Some(WdaState::Starting);
        }
        thread::spawn(move || {
            let r = start_wda(&sh);
            match r {
                Ok(()) => *sh.wda.lock().unwrap() = Some(WdaState::Running),
                Err(e) => {
                    kill_all(&mut sh.procs.lock().unwrap());
                    *sh.wda.lock().unwrap() = Some(WdaState::Off);
                    sh.alert("Kontrol kabel", e);
                }
            }
            sh.wda_step.lock().unwrap().clear();
        });
    }

    pub fn stop_wda(&self) {
        kill_all(&mut self.sh.procs.lock().unwrap());
        *self.sh.wda.lock().unwrap() = Some(WdaState::Off);
    }

    /// Dipanggil berkala: kalau proses WDA mati sendiri (kabel dicabut dsb.), tandai berhenti.
    pub fn check_wda(&self) {
        if self.sh.wda_state() != WdaState::Running {
            return;
        }
        let mut procs = self.sh.procs.lock().unwrap();
        let dead = procs.iter_mut().any(|c| matches!(c.try_wait(), Ok(Some(_))));
        if dead {
            kill_all(&mut procs);
            drop(procs);
            *self.sh.wda.lock().unwrap() = Some(WdaState::Off);
            self.sh.alert("Kontrol kabel", "Koneksi WebDriverAgent terputus. Cek kabel lalu mulai lagi.");
        }
    }
}

fn log_file(name: &str) -> Stdio {
    let _ = fs::create_dir_all(config::cfg_dir());
    File::create(config::cfg_dir().join(name)).map(Stdio::from).unwrap_or_else(|_| Stdio::null())
}

fn log_tail(name: &str) -> String {
    let s = fs::read_to_string(config::cfg_dir().join(name)).unwrap_or_default();
    friendly(&s, "")
}

fn spawn_logged(sh: &Shared, args: &[&str], log: &str) -> Result<(), String> {
    let child = ios(args)?
        .stdout(log_file(&format!("{log}.out.log")))
        .stderr(log_file(&format!("{log}.log")))
        .spawn()
        .map_err(|e| format!("Gagal menjalankan go-ios: {e}"))?;
    sh.procs.lock().unwrap().push(child);
    Ok(())
}

fn step(sh: &Shared, s: &str) {
    *sh.wda_step.lock().unwrap() = s.into();
}

fn start_wda(sh: &Shared) -> Result<(), String> {
    kill_all(&mut sh.procs.lock().unwrap());
    let d = sh.device().ok_or("Tidak ada iPhone tersambung lewat kabel.")?;
    let ua = d.arg();

    step(sh, "Mencari WebDriverAgent di iPhone...");
    let apps = parse_apps(&run(&["apps", "--list", &ua])?);
    let bundle = apps
        .iter()
        .map(|a| &a.0)
        .find(|id| id.to_lowercase().contains("webdriveragentrunner"))
        .or_else(|| apps.iter().find(|a| a.1.to_lowercase().contains("webdriveragent")).map(|a| &a.0))
        .cloned()
        .ok_or("WebDriverAgent belum terpasang di iPhone. Ikuti langkah \"Setup sekali\" di bawah.")?;

    if d.major() >= 17 {
        step(sh, "Membuka tunnel iOS 17+...");
        let has_tunnel = || run(&["tunnel", "ls"]).map(|o| o.contains(&d.udid)).unwrap_or(false);
        if !has_tunnel() {
            spawn_logged(sh, &["tunnel", "start", "--userspace", &ua], "usb-tunnel")?;
            let t0 = Instant::now();
            while !has_tunnel() {
                if t0.elapsed() > Duration::from_secs(30) {
                    return Err(format!("Tunnel iOS 17+ gagal dibuka. {}", log_tail("usb-tunnel.log")));
                }
                thread::sleep(Duration::from_millis(700));
            }
        }
    }

    step(sh, "Memasang developer image (sekali, bisa mengunduh)...");
    run(&["image", "auto", &ua]).map_err(|e| format!("Developer image gagal dipasang: {e}"))?;

    step(sh, "Menjalankan WebDriverAgent di iPhone...");
    let b = format!("--bundleid={bundle}");
    let tb = format!("--testrunnerbundleid={bundle}");
    spawn_logged(sh, &["runwda", &b, &tb, "--xctestconfig=WebDriverAgentRunner.xctest", &ua], "usb-wda")?;
    let (p1, p2) = (wda::WDA_PORT.to_string(), wda::MJPEG_PORT.to_string());
    spawn_logged(sh, &["forward", &p1, &p1, &ua], "usb-fwd-wda")?;
    spawn_logged(sh, &["forward", &p2, &p2, &ua], "usb-fwd-mjpeg")?;

    step(sh, "Menunggu WebDriverAgent siap...");
    let client = wda::Client::new();
    let t0 = Instant::now();
    loop {
        if client.ready() {
            return Ok(());
        }
        let exited = sh.procs.lock().unwrap().iter_mut().any(|c| matches!(c.try_wait(), Ok(Some(_))));
        if exited || t0.elapsed() > Duration::from_secs(90) {
            return Err(format!(
                "WebDriverAgent tidak mau jalan. {} Pastikan iPhone tidak terkunci, Developer Mode aktif, dan app WebDriverAgent sudah dipercaya (Settings > General > VPN & Device Management).",
                log_tail("usb-wda.log")
            ));
        }
        thread::sleep(Duration::from_millis(800));
    }
}

/// Satu foto/video di iPhone.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// path di iPhone, mis. /DCIM/100APPLE/IMG_0001.HEIC
    pub remote: String,
    pub dir: String,
    pub name: String,
    pub video: bool,
    /// path video pasangan Live Photo (IMG_0001.MOV untuk IMG_0001.HEIC)
    pub live: Option<String>,
    pub on_pc: bool,
    pub thumb: Option<PathBuf>,
}

const PHOTO_EXT: &[&str] = &["jpg", "jpeg", "heic", "heif", "png", "gif", "dng", "tif", "tiff", "webp"];
const VIDEO_EXT: &[&str] = &["mov", "mp4", "m4v", "hevc"];

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn stem_of(name: &str) -> &str {
    name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name)
}

/// Susun item galeri dari daftar path: hanya foto/video, video Live Photo digabung ke fotonya,
/// terbaru (folder & nomor terbesar) di depan.
pub fn gallery_items(files: &[String], dest: &Path) -> Vec<Item> {
    let mut by_key: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for f in files {
        let rel = f.trim_start_matches("/DCIM/");
        let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        by_key.entry((dir.to_string(), stem_of(name).to_string())).or_default().push(name.to_string());
    }
    let mut out = Vec::new();
    for ((dir, _), names) in by_key {
        let photo = names.iter().find(|n| PHOTO_EXT.contains(&ext_of(n).as_str()));
        let video = names.iter().find(|n| VIDEO_EXT.contains(&ext_of(n).as_str()));
        let path = |n: &str| if dir.is_empty() { format!("/DCIM/{n}") } else { format!("/DCIM/{dir}/{n}") };
        let (main, is_video, live) = match (photo, video) {
            (Some(p), Some(v)) => (p, false, Some(path(v))),
            (Some(p), None) => (p, false, None),
            (None, Some(v)) => (v, true, None),
            (None, None) => continue, // .AAE dan file lain
        };
        out.push(Item {
            remote: path(main),
            dir: dir.clone(),
            name: main.clone(),
            video: is_video,
            live,
            on_pc: fs::metadata(dest.join(&dir).join(main)).map(|m| m.len() > 0).unwrap_or(false),
            thumb: None,
        });
    }
    out.reverse();
    out
}

/// Thumbnail iOS: <cache>/<folder>/<nama file>/<n>.JPG; ambil yang paling tajam tapi masih kecil.
pub fn find_thumb(cache: &Path, dir: &str, name: &str) -> Option<PathBuf> {
    let d = cache.join(dir).join(name);
    let mut best: Option<(u64, PathBuf)> = None;
    for e in fs::read_dir(&d).into_iter().flatten().flatten() {
        let p = e.path();
        let ok = p.extension().map(|x| x.eq_ignore_ascii_case("jpg") || x.eq_ignore_ascii_case("jpeg")).unwrap_or(false);
        let len = e.metadata().map(|m| m.len()).unwrap_or(0);
        if !ok || len == 0 {
            continue;
        }
        let better = match &best {
            None => true,
            Some((b, _)) => (len <= 400_000 && (len > *b || *b > 400_000)) || (*b > 400_000 && len < *b),
        };
        if better {
            best = Some((len, p));
        }
    }
    best.map(|b| b.1)
}

/// Thumbnail iOS terbesar untuk preview (resolusi paling tinggi yang tersedia).
pub fn find_thumb_large(thumb: &Path) -> Option<PathBuf> {
    let dir = thumb.parent()?;
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().map(|x| x.eq_ignore_ascii_case("jpg")).unwrap_or(false))
        .max_by_key(|e| e.metadata().map(|m| m.len()).unwrap_or(0))
        .map(|e| e.path())
}

fn load_gallery(sh: &Shared, dest: &Path) -> Result<(), String> {
    let d = sh.device().ok_or("Tidak ada iPhone tersambung lewat kabel.")?;
    let ua = d.arg();
    *sh.gallery_msg.lock().unwrap() = "Membaca daftar foto & video...".into();
    let files = parse_tree(&run(&["fsync", "tree", "--path=/DCIM", &ua])?, "/DCIM");
    let mut items = gallery_items(&files, dest);
    let cache = config::cfg_dir().join("thumbs").join(transfer::sanitize(&d.udid));
    for it in items.iter_mut() {
        it.thumb = find_thumb(&cache, &it.dir, &it.name);
    }
    *sh.gallery.lock().unwrap() = items.clone();
    sh.gallery_rev.fetch_add(1, SeqCst);

    // thumbnail per folder (folder terbaru dulu); folder yang sudah lengkap di cache dilewati
    let mut dirs: Vec<String> = items.iter().map(|i| i.dir.clone()).collect();
    dirs.dedup();
    let _ = fs::create_dir_all(&cache);
    let mut missing_thumbs = false;
    for dir in dirs {
        if items.iter().filter(|i| i.dir == dir).all(|i| i.thumb.is_some()) {
            continue;
        }
        *sh.gallery_msg.lock().unwrap() = format!("Memuat thumbnail {dir}...");
        let src = format!("--srcPath=/PhotoData/Thumbnails/V2/DCIM/{dir}");
        let dst = format!("--dstPath={}", cache.display());
        if run(&["fsync", "pull", &src, &dst, &ua]).is_err() {
            missing_thumbs = true;
            continue;
        }
        for it in items.iter_mut().filter(|i| i.dir == dir) {
            it.thumb = find_thumb(&cache, &it.dir, &it.name);
        }
        let mut g = sh.gallery.lock().unwrap();
        for (gi, it) in g.iter_mut().zip(items.iter()) {
            if gi.remote == it.remote {
                gi.thumb = it.thumb.clone();
            }
        }
        drop(g);
        sh.gallery_rev.fetch_add(1, SeqCst);
    }
    *sh.gallery_msg.lock().unwrap() = if missing_thumbs || items.iter().any(|i| i.thumb.is_none()) {
        "Sebagian thumbnail tidak tersedia; file tetap bisa dipilih dan disalin.".into()
    } else {
        String::new()
    };
    Ok(())
}

fn dir_size(d: &Path) -> u64 {
    fs::read_dir(d).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

fn import_photos(sh: &Shared, dest: &Path, xfer: &transfer::Shared, only: Option<Vec<String>>) -> Result<(usize, u64), String> {
    let d = sh.device().ok_or("Tidak ada iPhone tersambung lewat kabel.")?;
    let ua = d.arg();
    let picked = only.is_some();
    let files = match only {
        Some(v) => v,
        None => {
            *sh.progress.lock().unwrap() = "Membaca daftar foto di iPhone...".into();
            parse_tree(&run(&["fsync", "tree", "--path=/DCIM", &ua])?, "/DCIM")
        }
    };
    // kelompokkan per folder (100APPLE, 101APPLE, ...) dan lewati yang sudah ada di PC
    let mut by_dir: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    for f in &files {
        let rel = f.trim_start_matches("/DCIM/");
        let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        let e = by_dir.entry(dir.to_string()).or_default();
        e.0 += 1;
        let local = dest.join(dir).join(name);
        if fs::metadata(&local).map(|m| m.len() == 0).unwrap_or(true) {
            e.1.push(f.clone());
        }
    }
    let missing: usize = by_dir.values().map(|v| v.1.len()).sum();
    if missing == 0 {
        return Ok((0, 0));
    }
    fs::create_dir_all(dest).map_err(|e| format!("Folder tujuan tidak bisa dibuat: {e}"))?;
    let id = xfer.add(&format!("Foto & video dari {} (USB)", d.name), Kind::FromPhone, None);
    let (mut done, mut bytes) = (0usize, 0u64);
    let mut fail = String::new();
    for (dir, (total, todo)) in &by_dir {
        if todo.is_empty() {
            continue;
        }
        if sh.cancel.load(SeqCst) {
            break;
        }
        let local_dir = dest.join(dir);
        let before = dir_size(&local_dir);
        if todo.len() == *total && !picked {
            // folder baru: tarik sekaligus (jauh lebih cepat), pantau ukurannya untuk progres
            let src = format!("--srcPath=/DCIM/{dir}");
            let dst = format!("--dstPath={}", dest.display());
            let mut child = ios(&["fsync", "pull", &src, &dst, &ua])?
                .stdout(Stdio::null())
                .stderr(log_file("usb-pull.log"))
                .spawn()
                .map_err(|e| e.to_string())?;
            loop {
                let now = dir_size(&local_dir).saturating_sub(before);
                *sh.progress.lock().unwrap() =
                    format!("{dir}: {} file, {} tersalin...", total, config::fmt_bytes(bytes + now));
                xfer.update(id, |a| a.done = bytes + now);
                if sh.cancel.load(SeqCst) {
                    let _ = child.kill();
                }
                match child.try_wait() {
                    Ok(Some(st)) => {
                        if !st.success() && !sh.cancel.load(SeqCst) {
                            fail = log_tail("usb-pull.log");
                        }
                        break;
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(400)),
                    Err(e) => {
                        fail = e.to_string();
                        break;
                    }
                }
            }
            bytes += dir_size(&local_dir).saturating_sub(before);
            done += todo.len();
        } else {
            for f in todo {
                if sh.cancel.load(SeqCst) {
                    break;
                }
                let name = f.rsplit('/').next().unwrap_or(f);
                *sh.progress.lock().unwrap() = format!("{done}/{missing} · {name}");
                let src = format!("--srcPath={f}");
                let dst = format!("--dstPath={}", local_dir.display());
                match run(&["fsync", "pull", &src, &dst, &ua]) {
                    Ok(_) => {
                        done += 1;
                        bytes += fs::metadata(local_dir.join(name)).map(|m| m.len()).unwrap_or(0);
                        xfer.update(id, |a| a.done = bytes);
                    }
                    Err(e) => fail = e,
                }
            }
        }
    }
    xfer.update(id, |a| {
        a.done = bytes;
        a.total = Some(bytes);
        a.name = format!("{done} foto & video dari {} (USB)", d.name);
        a.state = if fail.is_empty() && !sh.cancel.load(SeqCst) { AState::Done } else { AState::Failed };
    });
    if sh.cancel.load(SeqCst) {
        return Err(format!("Dibatalkan. {done} file sudah tersalin."));
    }
    if !fail.is_empty() {
        return Err(format!("Sebagian gagal ({done}/{missing} tersalin): {fail}"));
    }
    Ok((done, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_flat_windows() {
        let t = "|-100APPLE/\n|-IMG_0001.HEIC\n|-IMG_0002.MOV\n|-.MISC/\n|-101APPLE/\n|-IMG_0101.JPG\r\n";
        assert_eq!(
            parse_tree(t, "/DCIM"),
            vec!["/DCIM/100APPLE/IMG_0001.HEIC", "/DCIM/100APPLE/IMG_0002.MOV", "/DCIM/101APPLE/IMG_0101.JPG"]
        );
    }

    #[test]
    fn tree_indented() {
        let t = "|  |-100APPLE/\n|  |  |-A.JPG\n|  |-101APPLE/\n|  |  |-B.JPG\n|  |-C.JPG\n";
        assert_eq!(parse_tree(t, "/DCIM"), vec!["/DCIM/100APPLE/A.JPG", "/DCIM/101APPLE/B.JPG", "/DCIM/C.JPG"]);
    }

    #[test]
    fn gallery_groups_live_and_sorts() {
        let files: Vec<String> = [
            "/DCIM/100APPLE/IMG_0001.HEIC",
            "/DCIM/100APPLE/IMG_0001.MOV",
            "/DCIM/100APPLE/IMG_0002.MOV",
            "/DCIM/100APPLE/IMG_0003.AAE",
            "/DCIM/100APPLE/IMG_0003.JPG",
            "/DCIM/101APPLE/IMG_0100.PNG",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let dest = std::env::temp_dir().join("am-gallery-none");
        let g = gallery_items(&files, &dest);
        let names: Vec<_> = g.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["IMG_0100.PNG", "IMG_0003.JPG", "IMG_0002.MOV", "IMG_0001.HEIC"]);
        assert!(g[2].video);
        assert_eq!(g[3].live.as_deref(), Some("/DCIM/100APPLE/IMG_0001.MOV"));
        assert!(!g[3].video && !g[3].on_pc);
    }

    #[test]
    fn thumb_pick() {
        let c = std::env::temp_dir().join(format!("am-thumbs-{}", std::process::id()));
        let d = c.join("100APPLE").join("IMG_0001.HEIC");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("5003.JPG"), vec![0u8; 5_000]).unwrap();
        fs::write(d.join("5005.JPG"), vec![0u8; 60_000]).unwrap();
        fs::write(d.join("5009.JPG"), vec![0u8; 900_000]).unwrap();
        assert_eq!(find_thumb(&c, "100APPLE", "IMG_0001.HEIC").unwrap().file_name().unwrap(), "5005.JPG");
        assert!(find_thumb(&c, "100APPLE", "IMG_9999.HEIC").is_none());
        fs::remove_dir_all(&c).unwrap();
    }

    #[test]
    fn devices_and_apps() {
        let j = r#"{"deviceList":[{"Udid":"00008110-001","ProductName":"iPhone OS","ProductType":"iPhone14,5","ProductVersion":"17.5.1","ConnectionType":"USB"}]}"#;
        let d = parse_devices(j);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].major(), 17);
        assert!(d[0].usb);
        let apps = parse_apps("org.videolan.vlc-ios VLC 3.6.4\ncom.readdle.ReaddleDocsIPad Documents by Readdle 8.2\n");
        assert_eq!(apps[0], ("org.videolan.vlc-ios".into(), "VLC".into()));
        assert_eq!(apps[1].1, "Documents by Readdle");
    }

    #[test]
    fn friendly_errors() {
        let e = friendly(r#"{"level":"error","msg":"failed getting device list","err":"dial tcp 127.0.0.1:27015: connect: connection refused"}"#, "");
        assert!(e.starts_with("Driver iPhone belum ada"), "{e}");
    }
}
