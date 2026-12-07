//! Layar iPhone lewat kabel: membaca stream MJPEG WebDriverAgent (port 9100 diteruskan go-ios)
//! dan menyimpan frame terbaru untuk ditampilkan di jendela "Layar iPhone".
use crate::wda::MJPEG_PORT;
use eframe::egui::{Color32, ColorImage};
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Default)]
pub struct Shared {
    pub running: AtomicBool,
    pub frame: Mutex<Option<ColorImage>>,
    pub seq: AtomicU64,
    pub status: Mutex<String>,
}

pub struct Stream {
    pub sh: Arc<Shared>,
}

impl Stream {
    pub fn start() -> Self {
        let sh = Arc::new(Shared::default());
        sh.running.store(true, SeqCst);
        let s2 = sh.clone();
        thread::spawn(move || run(s2));
        Self { sh }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.sh.running.store(false, SeqCst);
    }
}

fn run(sh: Arc<Shared>) {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(2))
        .timeout_read(Duration::from_secs(5))
        .build();
    while sh.running.load(SeqCst) {
        *sh.status.lock().unwrap() = "Menyambung ke layar iPhone...".into();
        match agent.get(&format!("http://127.0.0.1:{MJPEG_PORT}/")).call() {
            Ok(resp) => {
                sh.status.lock().unwrap().clear();
                let mut r = resp.into_reader();
                let mut buf: Vec<u8> = Vec::with_capacity(1 << 20);
                let mut tmp = vec![0u8; 64 * 1024];
                while sh.running.load(SeqCst) {
                    match r.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    }
                    if let Some(jpg) = take_last_jpeg(&mut buf) {
                        if let Some(img) = decode(&jpg) {
                            *sh.frame.lock().unwrap() = Some(img);
                            sh.seq.fetch_add(1, SeqCst);
                        }
                    }
                    if buf.len() > 16 << 20 {
                        buf.clear(); // stream rusak, mulai ulang
                    }
                }
            }
            Err(_) => {
                *sh.status.lock().unwrap() = "Layar belum tersedia. Mulai kontrol kabel dulu.".into();
            }
        }
        for _ in 0..10 {
            if !sh.running.load(SeqCst) {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

fn find(h: &[u8], pat: &[u8], from: usize) -> Option<usize> {
    if h.len() < pat.len() {
        return None;
    }
    (from..=h.len() - pat.len()).find(|&i| &h[i..i + pat.len()] == pat)
}

/// Ambil JPEG utuh terakhir dari buffer (lewati frame lama kalau tertinggal) dan buang yang sudah dipakai.
pub fn take_last_jpeg(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    let mut last = None;
    let mut pos = 0;
    while let Some(s) = find(buf, &[0xFF, 0xD8, 0xFF], pos) {
        match find(buf, &[0xFF, 0xD9], s + 2) {
            Some(e) => {
                last = Some((s, e + 2));
                pos = e + 2;
            }
            None => break,
        }
    }
    let (s, e) = last?;
    let jpg = buf[s..e].to_vec();
    buf.drain(..e);
    Some(jpg)
}

fn decode(jpg: &[u8]) -> Option<ColorImage> {
    let mut d = jpeg_decoder::Decoder::new(jpg);
    let px = d.decode().ok()?;
    let info = d.info()?;
    let size = [info.width as usize, info.height as usize];
    match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => Some(ColorImage::from_rgb(size, &px)),
        jpeg_decoder::PixelFormat::L8 => Some(ColorImage {
            size,
            pixels: px.iter().map(|&g| Color32::from_gray(g)).collect(),
        }),
        _ => None,
    }
}

/// Baca thumbnail JPEG dari disk dan perkecil (sisi terpanjang <= `max`) supaya hemat memori.
pub fn load_thumb(path: &std::path::Path, max: usize) -> Option<ColorImage> {
    let img = decode(&std::fs::read(path).ok()?)?;
    Some(shrink(&img, max))
}

/// Perkecil gambar dengan rata-rata blok (cukup bagus untuk thumbnail).
pub fn shrink(img: &ColorImage, max: usize) -> ColorImage {
    let [w, h] = img.size;
    let k = ((w.max(h) + max - 1) / max).max(1);
    if k == 1 {
        return img.clone();
    }
    let (nw, nh) = (w / k, h / k);
    let mut px = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        for x in 0..nw {
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for dy in 0..k {
                for dx in 0..k {
                    let c = img.pixels[(y * k + dy) * w + x * k + dx];
                    r += c.r() as u32;
                    g += c.g() as u32;
                    b += c.b() as u32;
                }
            }
            let n = (k * k) as u32;
            px.push(Color32::from_rgb((r / n) as u8, (g / n) as u8, (b / n) as u8));
        }
    }
    ColorImage { size: [nw, nh], pixels: px }
}

#[cfg(test)]
mod tests {
    #[test]
    fn thumb_decode_and_shrink() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata/frame.jpg");
        let t = super::load_thumb(&p, 30).unwrap();
        assert_eq!(t.size, [13, 28]); // 39x84 -> faktor 3
        assert!(t.pixels[0].b() > 200, "warna biru terjaga");
    }

    use super::*;

    #[test]
    fn extracts_latest_frame() {
        let mut buf = b"--Bound\r\nContent-Length: 6\r\n\r\n".to_vec();
        buf.extend_from_slice(&[0xFF, 0xD8, 0xFF, 1, 0xFF, 0xD9]);
        buf.extend_from_slice(b"\r\n--Bound\r\n\r\n");
        buf.extend_from_slice(&[0xFF, 0xD8, 0xFF, 2, 0xFF, 0xD9]);
        buf.extend_from_slice(b"\r\n--Bound\r\n\r\n");
        buf.extend_from_slice(&[0xFF, 0xD8, 0xFF, 3]); // frame belum lengkap
        let j = take_last_jpeg(&mut buf).unwrap();
        assert_eq!(j, vec![0xFF, 0xD8, 0xFF, 2, 0xFF, 0xD9]);
        assert!(buf.starts_with(b"\r\n--Bound"));
        assert!(take_last_jpeg(&mut buf).is_none());
    }
}
