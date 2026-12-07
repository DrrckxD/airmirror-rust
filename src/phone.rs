//! Kontrol iPhone lewat ESP32 (mouse BLE). Protokol serial: lihat esp32-mouse/src/main.cpp.
//! Semua perintah dijalankan di satu thread pekerja supaya gerakan kursor berurutan.
use crate::{wda, win};
use serialport::{ClearBuffer, SerialPort};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Akselerasi pointer iOS bergantung kecepatan gerak. Dengan kecepatan konstan dan rendah
/// (STEP hitungan tiap INTERVAL detik) hubungan hitungan -> point jadi stabil dan bisa dikalibrasi.
pub const SPEEDS: [(&str, i64, f64); 3] = [("Pelan", 8, 0.010), ("Sedang", 20, 0.008), ("Cepat", 40, 0.008)];

pub const PRESETS: [(&str, f64, f64); 4] = [
    ("iPhone SE / 8 (375x667)", 375.0, 667.0),
    ("iPhone 12/13/14 (390x844)", 390.0, 844.0),
    ("iPhone 15/16 (393x852)", 393.0, 852.0),
    ("iPhone Plus/Pro Max (430x932)", 430.0, 932.0),
];

pub fn preset_size(name: &str) -> (f64, f64) {
    PRESETS.iter().find(|p| p.0 == name).map(|p| (p.1, p.2)).unwrap_or((390.0, 844.0))
}

pub enum Cmd {
    Connect,
    Params { w: f64, h: f64, scale: f64, speed: String },
    Home,
    TestTap,
    Press(f64, f64),
    DragTo(f64, f64),
    Release,
    Scroll(i32),
    Calibrate([f64; 4]),
    /// true = kontrol lewat kabel (WebDriverAgent), false = ESP32
    Backend(bool),
    /// ketik teks di iPhone (hanya mode kabel)
    Type(String),
    Shutdown,
}

/// Gerakan yang sedang berlangsung (mode kabel): dikirim utuh saat tombol dilepas.
struct Gesture {
    t0: Instant,
    pts: Vec<wda::Pt>,
}

#[derive(Default)]
pub struct Shared {
    pub usb_ok: AtomicBool,
    pub phone: AtomicBool,
    pub port: Mutex<String>,
    pub connecting: AtomicBool,
    pub calibrating: AtomicBool,
    pub alert: Mutex<Option<(String, String)>>,
    pub cal_scale: Mutex<Option<f64>>,
}

pub struct PhoneCtl {
    pub tx: Sender<Cmd>,
    pub shared: Arc<Shared>,
}

impl PhoneCtl {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        let shared = Arc::new(Shared::default());
        let w = Worker::new(shared.clone());
        thread::spawn(move || w.run(rx));
        Self { tx, shared }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

struct Worker {
    sh: Arc<Shared>,
    port: Option<Box<dyn SerialPort>>,
    link_gen: Arc<AtomicU64>,
    cx: f64,
    cy: f64,
    gestures: u32,
    scr_w: f64,
    scr_h: f64,
    scale: f64,
    step: i64,
    interval: f64,
    usb: bool,
    wda: wda::Client,
    gesture: Option<Gesture>,
    wda_err_at: Option<Instant>,
}

impl Worker {
    fn new(sh: Arc<Shared>) -> Self {
        Self {
            usb: false,
            wda: wda::Client::new(),
            gesture: None,
            wda_err_at: None,
            sh,
            port: None,
            link_gen: Arc::new(AtomicU64::new(0)),
            cx: 0.0,
            cy: 0.0,
            gestures: 0,
            scr_w: 390.0,
            scr_h: 844.0,
            scale: 1.0,
            step: 20,
            interval: 0.008,
        }
    }

    fn alert(&self, t: &str, m: impl Into<String>) {
        *self.sh.alert.lock().unwrap() = Some((t.into(), m.into()));
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        let mut pending: VecDeque<Cmd> = VecDeque::new();
        loop {
            let cmd = match pending.pop_front() {
                Some(c) => c,
                None => match rx.recv() {
                    Ok(c) => c,
                    Err(_) => break,
                },
            };
            // Buang gerakan drag lama kalau antrean menumpuk: cukup posisi terakhir.
            // (mode kabel tidak perlu: gerakan baru dikirim saat dilepas, jadi semua titik dipakai)
            let cmd = if let (Cmd::DragTo(x, y), false) = (&cmd, self.usb) {
                let (mut x, mut y) = (*x, *y);
                while let Ok(n) = rx.try_recv() {
                    match n {
                        Cmd::DragTo(a, b) => (x, y) = (a, b),
                        other => {
                            pending.push_back(other);
                            break;
                        }
                    }
                }
                Cmd::DragTo(x, y)
            } else {
                cmd
            };
            let cmd = match cmd {
                Cmd::Backend(usb) => {
                    self.usb = usb;
                    self.gesture = None;
                    self.wda.reset();
                    continue;
                }
                c if self.usb => match self.run_usb(c) {
                    Some(c) => c,
                    None => continue,
                },
                c => c,
            };
            match cmd {
                Cmd::Connect => {
                    let r = self.connect();
                    self.sh.connecting.store(false, SeqCst);
                    match r {
                        Ok(p) => self.alert("ESP32", format!("Terhubung di {p}")),
                        Err(e) => self.alert("ESP32", e),
                    }
                }
                Cmd::Params { w, h, scale, speed } => {
                    self.scr_w = w;
                    self.scr_h = h;
                    self.scale = (scale * 100.0).round() / 100.0;
                    let s = SPEEDS.iter().find(|s| s.0 == speed).unwrap_or(&SPEEDS[1]);
                    self.step = s.1;
                    self.interval = s.2;
                }
                Cmd::Home => self.home(),
                Cmd::TestTap => {
                    self.home();
                    self.tap(0.5, 0.5);
                }
                Cmd::Press(x, y) => self.press(x, y),
                Cmd::DragTo(x, y) => self.move_to(x, y),
                Cmd::Release => {
                    self.send("U");
                }
                Cmd::Scroll(n) => {
                    self.send(&format!("W {n}"));
                }
                Cmd::Calibrate(r) => {
                    let res = self.calibrate(r);
                    self.sh.calibrating.store(false, SeqCst);
                    match res {
                        Ok((s, sx, sy)) => {
                            self.scale = (s * 100.0).round() / 100.0;
                            *self.sh.cal_scale.lock().unwrap() = Some(self.scale);
                            self.alert(
                                "Kalibrasi",
                                format!("Skala terukur x{s:.2} (x: {sx:.2}, y: {sy:.2}). Sudah diterapkan."),
                            );
                        }
                        Err(e) => self.alert("Kalibrasi", format!("Gagal: {e}")),
                    }
                }
                Cmd::Type(_) | Cmd::Backend(_) => {}
                Cmd::Shutdown => {
                    self.send("U");
                    self.close();
                    break;
                }
            }
        }
    }

    /// Mode kabel: terjemahkan perintah ke WebDriverAgent. Mengembalikan perintah yang
    /// tetap harus ditangani jalur biasa (Connect, Params, Shutdown).
    fn run_usb(&mut self, cmd: Cmd) -> Option<Cmd> {
        let r = match cmd {
            Cmd::Press(x, y) => {
                self.gesture = Some(Gesture { t0: Instant::now(), pts: vec![(x, y)] });
                Ok(())
            }
            Cmd::DragTo(x, y) => {
                if let Some(g) = &mut self.gesture {
                    let last = *g.pts.last().unwrap();
                    if (x - last.0).hypot(y - last.1) > 0.006 {
                        g.pts.push((x, y));
                    }
                }
                Ok(())
            }
            Cmd::Release => match self.gesture.take() {
                Some(g) => {
                    let (hold, mv, pts) = classify(&g.pts, g.t0.elapsed().as_millis() as u64);
                    self.wda.gesture(&pts, hold, mv)
                }
                None => Ok(()),
            },
            Cmd::Scroll(n) => {
                let d = if n > 0 { 0.22 } else { -0.22 };
                self.wda.gesture(&[(0.5, 0.5 - d / 2.0), (0.5, 0.5 + d / 2.0)], 0, 140)
            }
            Cmd::Home => self.wda.home(),
            Cmd::TestTap => self.wda.tap((0.5, 0.5)),
            Cmd::Type(s) => self.wda.type_text(&s),
            Cmd::Calibrate(_) => {
                self.sh.calibrating.store(false, SeqCst);
                Ok(())
            }
            other => return Some(other),
        };
        if let Err(e) = r {
            self.wda.reset();
            // jangan banjiri layar dengan alert kalau banyak klik gagal berturut-turut
            if self.wda_err_at.map_or(true, |t| t.elapsed() > Duration::from_secs(5)) {
                self.wda_err_at = Some(Instant::now());
                self.alert("Kontrol kabel", e);
            }
        }
        None
    }

    // ---------- koneksi ----------
    fn connect(&mut self) -> Result<String, String> {
        let name = find_port().ok_or(
            "ESP32 tidak ditemukan. Colok board lewat USB dan pastikan firmware sudah di-flash.".to_string(),
        )?;
        self.close();
        let p = serialport::new(&name, 115200)
            .timeout(Duration::from_millis(100))
            .open()
            .map_err(|e| format!("Gagal membuka {name}: {e}"))?;
        let reader = p.try_clone().map_err(|e| e.to_string())?;
        let gen = self.link_gen.fetch_add(1, SeqCst) + 1;
        let (sh, lg) = (self.sh.clone(), self.link_gen.clone());
        thread::spawn(move || read_loop(reader, sh, lg, gen));
        self.port = Some(p);
        self.sh.usb_ok.store(true, SeqCst);
        *self.sh.port.lock().unwrap() = name.clone();
        self.send("S");
        Ok(name)
    }

    fn close(&mut self) {
        self.link_gen.fetch_add(1, SeqCst);
        self.port = None;
        self.sh.usb_ok.store(false, SeqCst);
        self.sh.phone.store(false, SeqCst);
        self.sh.port.lock().unwrap().clear();
    }

    fn send(&mut self, c: &str) -> bool {
        let Some(p) = self.port.as_mut() else { return false };
        if p.write_all(format!("{c}\n").as_bytes()).is_err() {
            self.close();
            return false;
        }
        true
    }

    // ---------- gerakan ----------
    fn home(&mut self) {
        self.send("H");
        self.cx = 0.0;
        self.cy = 0.0;
        self.gestures = 0;
        thread::sleep(Duration::from_millis(300)); // tunggu ESP32 selesai homing
    }

    fn slow_move(&mut self, dx: i64, dy: i64) {
        let n = ((dx.abs().max(dy.abs()) + self.step - 1) / self.step).max(1);
        let t0 = Instant::now();
        let (mut px, mut py) = (0i64, 0i64);
        for i in 1..=n {
            let f = i as f64 / n as f64;
            let (nx, ny) = ((dx as f64 * f).round() as i64, (dy as f64 * f).round() as i64);
            if nx != px || ny != py {
                self.send(&format!("M {} {}", nx - px, ny - py));
                (px, py) = (nx, ny);
            }
            let wait = self.interval * i as f64 - t0.elapsed().as_secs_f64();
            if wait > 0.0 {
                thread::sleep(Duration::from_secs_f64(wait));
            }
        }
    }

    /// fx, fy = posisi 0..1 di layar iPhone.
    fn move_to(&mut self, fx: f64, fy: f64) {
        let tx = fx.clamp(0.0, 1.0) * self.scr_w * self.scale;
        let ty = fy.clamp(0.0, 1.0) * self.scr_h * self.scale;
        let (dx, dy) = ((tx - self.cx).round() as i64, (ty - self.cy).round() as i64);
        if dx != 0 || dy != 0 {
            self.slow_move(dx, dy);
        }
        self.cx = tx;
        self.cy = ty;
    }

    fn press(&mut self, fx: f64, fy: f64) {
        if self.gestures >= 12 {
            self.home(); // homing berkala supaya drift tidak menumpuk
        }
        self.gestures += 1;
        self.move_to(fx, fy);
        self.send("D");
    }

    fn tap(&mut self, fx: f64, fy: f64) {
        self.press(fx, fy);
        self.send("U");
    }

    /// Ukur skala (hitungan mouse per point) dari posisi kursor asli di layar mirror.
    fn calibrate(&mut self, r: [f64; 4]) -> Result<(f64, f64, f64), String> {
        let (x, y, w, h) = (r[0] as i32, r[1] as i32, r[2] as i32, r[3] as i32);
        let grab = || win::capture_gray(x, y, w, h).ok_or("Gagal mengambil gambar layar.".to_string());
        let pause = || thread::sleep(Duration::from_millis(800));
        self.home();
        self.slow_move(250, 250);
        pause();
        let a = grab()?;
        self.slow_move(320, 0);
        pause();
        let b = grab()?;
        self.slow_move(0, 320);
        pause();
        let c = grab()?;
        self.cx = 570.0;
        self.cy = 570.0;
        let (wu, hu) = (w as usize, h as usize);
        let mx = measure_shift(&a, &b, wu, hu, true);
        let my = measure_shift(&b, &c, wu, hu, false);
        let px_x = mx * self.scr_w / w as f64; // point yang ditempuh
        let px_y = my * self.scr_h / h as f64;
        if px_x < 5.0 || px_y < 5.0 {
            return Err("Kursor tidak terdeteksi di layar mirror. Pastikan AssistiveTouch aktif dan iPhone sedang tersambung.".into());
        }
        let (sx, sy) = (320.0 / px_x, 320.0 / px_y);
        if !(0.1 < sx && sx < 6.0 && 0.1 < sy && sy < 6.0) {
            return Err(format!("Hasil ukur tidak masuk akal (x{sx:.2} / y{sy:.2})."));
        }
        Ok(((sx + sy) / 2.0, sx, sy))
    }
}

/// Tentukan jenis gerakan dari jejak jari: (tahan ms, durasi gerak ms, titik).
/// Diam & singkat = tap, diam & lama = tekan lama, bergerak = swipe/drag.
pub fn classify(pts: &[wda::Pt], elapsed_ms: u64) -> (u64, u64, Vec<wda::Pt>) {
    let first = pts[0];
    let moved = pts.iter().map(|p| (p.0 - first.0).hypot(p.1 - first.1)).fold(0.0, f64::max);
    if moved < 0.012 {
        let hold = if elapsed_ms > 450 { elapsed_ms.min(3000) } else { 40 };
        return (hold, 0, vec![first]);
    }
    // maksimal 12 titik supaya permintaan ke WDA tetap kecil
    let n = pts.len();
    let keep: Vec<wda::Pt> = if n <= 12 {
        pts.to_vec()
    } else {
        (0..12).map(|i| pts[i * (n - 1) / 11]).collect()
    };
    (0, elapsed_ms.clamp(80, 1500), keep)
}

fn find_port() -> Option<String> {
    for info in serialport::available_ports().ok()? {
        let Ok(mut s) = serialport::new(&info.port_name, 115200).timeout(Duration::from_millis(200)).open() else {
            continue;
        };
        // sama seperti default pyserial: DTR lalu RTS aktif (urutan ini tidak me-reset ESP32)
        let _ = s.write_data_terminal_ready(true);
        let _ = s.write_request_to_send(true);
        thread::sleep(Duration::from_millis(150));
        let _ = s.clear(ClearBuffer::Input);
        if s.write_all(b"P\n").is_err() {
            continue;
        }
        let end = Instant::now() + Duration::from_millis(1200);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 64];
        while Instant::now() < end {
            if let Ok(n) = s.read(&mut tmp) {
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"PONG") {
                    return Some(info.port_name);
                }
            }
        }
    }
    None
}

fn read_loop(mut p: Box<dyn SerialPort>, sh: Arc<Shared>, gen: Arc<AtomicU64>, mine: u64) {
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 64];
    while gen.load(SeqCst) == mine {
        match p.read(&mut tmp) {
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(_) => break,
        }
        while let Some(i) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=i).collect();
            match String::from_utf8_lossy(&line).trim() {
                "CONN 1" | "EVENT connected" => sh.phone.store(true, SeqCst),
                "CONN 0" | "EVENT disconnected" => sh.phone.store(false, SeqCst),
                _ => {}
            }
        }
    }
    if gen.load(SeqCst) == mine {
        sh.usb_ok.store(false, SeqCst);
        sh.phone.store(false, SeqCst);
    }
}

/// Jarak (piksel) antara posisi kursor di frame a dan b dari selisih gambar (2-means 1D).
pub fn measure_shift(a: &[u8], b: &[u8], w: usize, h: usize, horizontal: bool) -> f64 {
    if a.len() < w * h || b.len() < w * h {
        return 0.0;
    }
    let mut pos = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if (a[i] as i16 - b[i] as i16).abs() > 18 {
                pos.push(if horizontal { x } else { y } as f64);
            }
        }
    }
    if pos.len() < 30 {
        return 0.0;
    }
    let mut c1 = pos.iter().cloned().fold(f64::MAX, f64::min);
    let mut c2 = pos.iter().cloned().fold(f64::MIN, f64::max);
    for _ in 0..20 {
        let (mut s1, mut n1, mut s2, mut n2) = (0.0, 0usize, 0.0, 0usize);
        for &p in &pos {
            if (p - c1).abs() <= (p - c2).abs() {
                s1 += p;
                n1 += 1;
            } else {
                s2 += p;
                n2 += 1;
            }
        }
        if n1 == 0 || n2 == 0 {
            return 0.0;
        }
        let (m1, m2) = (s1 / n1 as f64, s2 / n2 as f64);
        let done = (m1 - c1).abs() < 0.01 && (m2 - c2).abs() < 0.01;
        (c1, c2) = (m1, m2);
        if done {
            break;
        }
    }
    (c2 - c1).abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_gestures() {
        let (h, m, p) = classify(&[(0.5, 0.5), (0.501, 0.5)], 120);
        assert_eq!((h, m, p.len()), (40, 0, 1));
        let (h, _, p) = classify(&[(0.5, 0.5)], 900);
        assert_eq!((h, p.len()), (900, 1));
        let path: Vec<_> = (0..50).map(|i| (0.5, 0.8 - i as f64 * 0.01)).collect();
        let (h, m, p) = classify(&path, 300);
        assert_eq!((h, m, p.len()), (0, 300, 12));
        assert_eq!(p[0], path[0]);
        assert_eq!(p[11], path[49]);
    }

    #[test]
    fn shift_two_blobs() {
        let (w, h) = (200, 50);
        let mut a = vec![0u8; w * h];
        let mut b = vec![0u8; w * h];
        for y in 10..20 {
            for x in 20..30 {
                a[y * w + x] = 255;
            }
            for x in 120..130 {
                b[y * w + x] = 255;
            }
        }
        let d = measure_shift(&a, &b, w, h, true);
        assert!((d - 100.0).abs() < 0.5, "{d}");
    }
}
