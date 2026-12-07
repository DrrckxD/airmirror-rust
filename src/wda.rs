//! Klien WebDriverAgent (WDA): tap, swipe, tahan, ketik, dan tombol Home lewat HTTP.
//! WDA berjalan di iPhone; port 8100 diteruskan ke PC oleh go-ios (`ios forward`).
//! Koordinat dalam "point" layar iPhone, jadi tidak perlu kalibrasi seperti mouse ESP32.
use serde_json::{json, Value};
use std::time::Duration;

pub const WDA_PORT: u16 = 8100;
pub const MJPEG_PORT: u16 = 9100;

pub struct Client {
    base: String,
    agent: ureq::Agent,
    session: Option<String>,
    pub size: (f64, f64),
}

fn err_str(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, r) => {
            let body = r.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["value"]["message"].as_str().map(str::to_string))
                .unwrap_or(body);
            format!("WDA {code}: {}", msg.chars().take(200).collect::<String>())
        }
        ureq::Error::Transport(t) => format!("WDA tidak bisa dihubungi ({t}). Pastikan kontrol kabel sudah dimulai."),
    }
}

/// Satu titik gerakan: posisi relatif 0..1 di layar.
pub type Pt = (f64, f64);

impl Client {
    pub fn new() -> Self {
        Self {
            base: format!("http://127.0.0.1:{WDA_PORT}"),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(2))
                .timeout(Duration::from_secs(20))
                .build(),
            session: None,
            size: (0.0, 0.0),
        }
    }

    pub fn reset(&mut self) {
        self.session = None;
    }

    /// WDA siap menerima perintah?
    pub fn ready(&self) -> bool {
        self.agent
            .get(&format!("{}/status", self.base))
            .timeout(Duration::from_secs(2))
            .call()
            .is_ok()
    }

    fn post(&self, path: &str, body: Value) -> Result<Value, String> {
        self.agent
            .post(&format!("{}{path}", self.base))
            .send_json(body)
            .map_err(err_str)?
            .into_json()
            .map_err(|e| e.to_string())
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        self.agent.get(&format!("{}{path}", self.base)).call().map_err(err_str)?.into_json().map_err(|e| e.to_string())
    }

    fn session(&mut self) -> Result<String, String> {
        if let Some(s) = &self.session {
            return Ok(s.clone());
        }
        let v = self.post("/session", json!({"capabilities": {"alwaysMatch": {}, "firstMatch": [{}]}}))?;
        let sid = v["sessionId"]
            .as_str()
            .or_else(|| v["value"]["sessionId"].as_str())
            .ok_or("WDA tidak memberi sessionId")?
            .to_string();
        let sz = self.get(&format!("/session/{sid}/window/size"))?;
        let (w, h) = (sz["value"]["width"].as_f64().unwrap_or(0.0), sz["value"]["height"].as_f64().unwrap_or(0.0));
        if w <= 0.0 || h <= 0.0 {
            return Err("WDA tidak memberi ukuran layar".into());
        }
        self.size = (w, h);
        // stream layar lewat kabel: cukup ringan tapi tetap tajam
        let _ = self.post(
            &format!("/session/{sid}/appium/settings"),
            json!({"settings": {"mjpegServerFramerate": 30, "mjpegScalingFactor": 60, "mjpegServerScreenshotQuality": 60}}),
        );
        self.session = Some(sid.clone());
        Ok(sid)
    }

    /// Jalankan perintah dengan sesi; kalau sesi kedaluwarsa, buat ulang sekali.
    fn with_session(&mut self, f: impl Fn(&Self, &str) -> Result<Value, String>) -> Result<Value, String> {
        let sid = self.session()?;
        match f(self, &sid) {
            Err(e) if e.contains("404") || e.to_lowercase().contains("session") => {
                self.reset();
                let sid = self.session()?;
                f(self, &sid)
            }
            r => r,
        }
    }

    /// Gerakan jari: `pts` relatif 0..1, tahan `hold_ms` di titik pertama, lalu bergerak selama `move_ms`.
    pub fn gesture(&mut self, pts: &[Pt], hold_ms: u64, move_ms: u64) -> Result<(), String> {
        if pts.is_empty() {
            return Ok(());
        }
        self.session()?;
        let body = gesture_body(pts, self.size, hold_ms, move_ms);
        self.with_session(|c, sid| c.post(&format!("/session/{sid}/actions"), body.clone())).map(|_| ())
    }

    pub fn tap(&mut self, p: Pt) -> Result<(), String> {
        self.gesture(&[p], 40, 0)
    }

    pub fn home(&mut self) -> Result<(), String> {
        self.post("/wda/homescreen", json!({})).map(|_| ())
    }

    pub fn type_text(&mut self, s: &str) -> Result<(), String> {
        let chars: Vec<String> = s.chars().map(String::from).collect();
        self.with_session(|c, sid| c.post(&format!("/session/{sid}/wda/keys"), json!({"value": chars}))).map(|_| ())
    }
}

/// Body W3C Actions untuk satu jari.
pub fn gesture_body(pts: &[Pt], size: (f64, f64), hold_ms: u64, move_ms: u64) -> Value {
    let px = |p: &Pt| {
        (
            (p.0.clamp(0.0, 1.0) * size.0).round().min(size.0 - 1.0).max(0.0),
            (p.1.clamp(0.0, 1.0) * size.1).round().min(size.1 - 1.0).max(0.0),
        )
    };
    let (x0, y0) = px(&pts[0]);
    let mut acts = vec![
        json!({"type": "pointerMove", "duration": 0, "x": x0, "y": y0}),
        json!({"type": "pointerDown", "button": 0}),
    ];
    if hold_ms > 0 {
        acts.push(json!({"type": "pause", "duration": hold_ms}));
    }
    let rest = &pts[1..];
    if !rest.is_empty() {
        let step = (move_ms / rest.len() as u64).max(10);
        for p in rest {
            let (x, y) = px(p);
            acts.push(json!({"type": "pointerMove", "duration": step, "x": x, "y": y}));
        }
    }
    acts.push(json!({"type": "pointerUp", "button": 0}));
    json!({"actions": [{"type": "pointer", "id": "finger1", "parameters": {"pointerType": "touch"}, "actions": acts}]})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_body() {
        let b = gesture_body(&[(0.5, 0.5)], (390.0, 844.0), 40, 0);
        let a = &b["actions"][0]["actions"];
        assert_eq!(a[0]["x"], 195.0);
        assert_eq!(a[0]["y"], 422.0);
        assert_eq!(a[1]["type"], "pointerDown");
        assert_eq!(a[2]["duration"], 40);
        assert_eq!(a[3]["type"], "pointerUp");
    }

    #[test]
    fn swipe_body_clamps() {
        let b = gesture_body(&[(0.5, 0.9), (0.5, 0.5), (0.5, -0.2)], (390.0, 844.0), 0, 300);
        let a = b["actions"][0]["actions"].as_array().unwrap();
        assert_eq!(a.len(), 5); // move, down, move, move, up
        assert_eq!(a[3]["y"], 0.0);
        assert_eq!(a[2]["duration"], 150);
    }
}
