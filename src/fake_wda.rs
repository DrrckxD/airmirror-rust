//! Tes integrasi mode kabel tanpa iPhone: WebDriverAgent palsu di port 8100 (HTTP) dan 9100 (MJPEG).
#![cfg(test)]
use crate::phone::{Cmd, PhoneCtl};
use crate::{screen, wda};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const FRAME: &[u8] = include_bytes!("testdata/frame.jpg");

fn start_fake(log: Arc<Mutex<Vec<(String, Value)>>>) {
    let srv = tiny_http::Server::http(("127.0.0.1", wda::WDA_PORT)).expect("port 8100 bebas");
    thread::spawn(move || {
        for mut rq in srv.incoming_requests() {
            let mut body = String::new();
            let _ = rq.as_reader().read_to_string(&mut body);
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let path = rq.url().to_string();
            log.lock().unwrap().push((format!("{} {path}", rq.method()), v));
            let resp = match path.as_str() {
                "/status" => json!({"value": {"ready": true}}),
                "/session" => json!({"sessionId": "S1", "value": {"sessionId": "S1"}}),
                p if p.ends_with("/window/size") => json!({"value": {"width": 390, "height": 844}}),
                _ => json!({"value": null}),
            };
            let _ = rq.respond(tiny_http::Response::from_string(resp.to_string()));
        }
    });
    let mj = tiny_http::Server::http(("127.0.0.1", wda::MJPEG_PORT)).expect("port 9100 bebas");
    thread::spawn(move || {
        for rq in mj.incoming_requests() {
            let mut data = Vec::new();
            for _ in 0..3 {
                data.extend_from_slice(b"--BoundaryString\r\nContent-type: image/jpg\r\n\r\n");
                data.extend_from_slice(FRAME);
                data.extend_from_slice(b"\r\n");
            }
            let _ = rq.respond(tiny_http::Response::from_data(data));
        }
    });
}

fn wait_for(log: &Arc<Mutex<Vec<(String, Value)>>>, n: usize) {
    let t0 = Instant::now();
    while log.lock().unwrap().iter().filter(|e| e.0.contains("/actions") || e.0.contains("homescreen") || e.0.contains("/keys")).count() < n {
        assert!(t0.elapsed() < Duration::from_secs(5), "timeout: {:?}", log.lock().unwrap());
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn cable_control_and_screen() {
    let log = Arc::new(Mutex::new(Vec::new()));
    start_fake(log.clone());

    // kontrol: klik, swipe, Home, ketik lewat worker yang sama dengan jendela mirror
    let p = PhoneCtl::new();
    p.send(Cmd::Backend(true));
    p.send(Cmd::Press(0.5, 0.25));
    p.send(Cmd::Release);
    wait_for(&log, 1);
    p.send(Cmd::Press(0.5, 0.8));
    for i in 1..=20 {
        p.send(Cmd::DragTo(0.5, 0.8 - i as f64 * 0.03));
    }
    p.send(Cmd::Release);
    p.send(Cmd::Home);
    p.send(Cmd::Type("hi".into()));
    wait_for(&log, 4);

    let l = log.lock().unwrap().clone();
    let acts: Vec<&Value> = l.iter().filter(|e| e.0.ends_with("/session/S1/actions")).map(|e| &e.1).collect();
    assert_eq!(acts.len(), 2, "{l:?}");
    let tap = &acts[0]["actions"][0]["actions"];
    assert_eq!((tap[0]["x"].as_f64(), tap[0]["y"].as_f64()), (Some(195.0), Some(211.0)));
    let swipe = acts[1]["actions"][0]["actions"].as_array().unwrap();
    assert!(swipe.len() > 4, "swipe punya banyak titik");
    assert!(swipe[swipe.len() - 2]["y"].as_f64().unwrap() < 200.0, "swipe ke atas");
    assert!(l.iter().any(|e| e.0 == "POST /wda/homescreen"));
    let keys = l.iter().find(|e| e.0.ends_with("/wda/keys")).unwrap();
    assert_eq!(keys.1["value"], json!(["h", "i"]));
    assert_eq!(l.iter().filter(|e| e.0 == "POST /session").count(), 1, "sesi dipakai ulang");

    // layar: frame MJPEG terbaca dan ter-decode
    let s = screen::Stream::start();
    let t0 = Instant::now();
    loop {
        if let Some(img) = s.sh.frame.lock().unwrap().as_ref() {
            assert_eq!(img.size, [39, 84]);
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "frame tidak datang");
        thread::sleep(Duration::from_millis(20));
    }
    p.send(Cmd::Shutdown);
}
