//! Hanya build debug: menjalankan klik, tombol, dan tangkapan gambar dari argumen
//! `--script=size:416,760;click:120,300;key:Tab;shot:C:\tmp\a.ppm;quit`
//! supaya tampilan bisa diuji tanpa memakai mouse, keyboard, atau layar pengguna.
use eframe::egui::*;
use std::collections::VecDeque;
use std::io::Write;
use std::time::{Duration, Instant};

pub struct Script {
    steps: VecDeque<String>,
    next: Instant,
    shot: Option<String>,
}

impl Script {
    pub fn from_args() -> Option<Self> {
        let s = std::env::args().find_map(|a| a.strip_prefix("--script=").map(str::to_string))?;
        Some(Self {
            steps: s.split(';').map(|x| x.trim().to_string()).collect(),
            next: Instant::now() + Duration::from_millis(800),
            shot: None,
        })
    }

    /// Dipanggil sebelum tiap frame. Mengembalikan langkah yang harus dikerjakan aplikasi sendiri.
    pub fn feed(&mut self, ctx: &Context, input: &mut RawInput) -> Option<String> {
        ctx.request_repaint();
        input.focused = true; // cincin fokus hanya digambar di jendela aktif
        for e in &input.events {
            if let (Event::Screenshot { image, .. }, Some(path)) = (e, self.shot.take()) {
                save_ppm(image, &path);
            }
        }
        if self.shot.is_some() || Instant::now() < self.next {
            return None;
        }
        self.next = Instant::now() + Duration::from_millis(330); // lebih lama dari transisi terpanjang
        let step = self.steps.pop_front()?;
        let (cmd, arg) = step.split_once(':').unwrap_or((&step, ""));
        let xy = || {
            let (x, y) = arg.split_once(',').unwrap_or(("0", "0"));
            pos2(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0))
        };
        let button = |pressed| Event::PointerButton {
            pos: xy(),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        match cmd {
            "size" => ctx.send_viewport_cmd(ViewportCommand::InnerSize(xy().to_vec2())),
            "move" => input.events.push(Event::PointerMoved(xy())),
            "click" => input.events.extend([Event::PointerMoved(xy()), button(true), button(false)]),
            "scroll" => input.events.push(Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: xy().to_vec2(),
                modifiers: Modifiers::NONE,
            }),
            "key" => {
                if let Some(key) = Key::from_name(arg) {
                    for pressed in [true, false] {
                        input.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
                    }
                }
            }
            "shot" => {
                self.shot = Some(arg.to_string());
                ctx.send_viewport_cmd(ViewportCommand::Screenshot);
            }
            "quit" => ctx.send_viewport_cmd(ViewportCommand::Close),
            _ => return Some(step),
        }
        None
    }
}

fn save_ppm(img: &ColorImage, path: &str) {
    let mut buf = format!("P6\n{} {}\n255\n", img.size[0], img.size[1]).into_bytes();
    buf.extend(img.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b()]));
    if let Err(e) = std::fs::File::create(path).and_then(|mut f| f.write_all(&buf)) {
        eprintln!("gagal menyimpan {path}: {e}");
    }
}
