//! ADS-B from readsb's JSON files (/run/readsb by default). Read-only; readsb
//! rewrites aircraft.json every second.

use crate::state::{now, Aircraft, Link, Shared};
use serde_json::Value;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

/// readsb rewrites aircraft.json every second; older than this means it stopped
/// (usually because sdr-app lent the dongle to another program).
pub const STALE_SECS: f64 = 10.0;

pub fn spawn(state: Shared, dir: PathBuf) {
    thread::spawn(move || {
        let mut tick = 0u64;
        loop {
            if tick % 30 == 0 {
                if let Ok(s) = std::fs::read_to_string(dir.join("receiver.json")) {
                    if let Some(rx) = parse_receiver(&s) {
                        state.lock().unwrap().adsb.receiver = Some(rx);
                    }
                }
            }
            if tick % 10 == 0 {
                if let Ok(s) = std::fs::read_to_string(dir.join("stats.json")) {
                    let st = parse_stats(&s);
                    let mut g = state.lock().unwrap();
                    g.adsb.msg_rate = st.rate;
                    g.adsb.signal_db = st.signal;
                    g.adsb.noise_db = st.noise;
                }
            }
            match std::fs::read_to_string(dir.join("aircraft.json")) {
                Ok(s) => match parse_aircraft(&s) {
                    Some(snap) => apply(&state, snap),
                    None => state.lock().unwrap().adsb.link = Link::Down("bad aircraft.json".into()),
                },
                Err(e) => {
                    state.lock().unwrap().adsb.link = Link::Down(format!("{}: {e}", dir.display()));
                }
            }
            tick += 1;
            thread::sleep(Duration::from_secs(1));
        }
    });
}

pub struct Snapshot {
    pub now: f64,
    pub messages: Option<u64>,
    pub aircraft: Vec<Aircraft>,
}

fn apply(state: &Shared, snap: Snapshot) {
    let mut g = state.lock().unwrap();
    let a = &mut g.adsb;
    a.updated = Some(snap.now);
    a.messages_total = snap.messages;
    a.link = if now() - snap.now > STALE_SECS {
        Link::Down("readsb stopped (SDR lent out?)".into())
    } else {
        Link::Up
    };
    for ac in &snap.aircraft {
        if let (Some(la), Some(lo), Some(t)) = (ac.lat, ac.lon, ac.last_pos) {
            a.push_trail(&ac.hex, la, lo, t);
        }
    }
    a.aircraft = snap.aircraft;
    a.prune_trails();
}

pub fn parse_receiver(s: &str) -> Option<(f64, f64)> {
    let v: Value = serde_json::from_str(s).ok()?;
    Some((v.get("lat")?.as_f64()?, v.get("lon")?.as_f64()?))
}

pub struct Stats {
    pub rate: Option<f64>,
    pub signal: Option<f64>,
    pub noise: Option<f64>,
}

pub fn parse_stats(s: &str) -> Stats {
    let v: Value = serde_json::from_str(s).unwrap_or(Value::Null);
    let m = &v["last1min"];
    let span = m["end"].as_f64().zip(m["start"].as_f64()).map(|(e, s)| e - s);
    let rate = match (m["messages_valid"].as_f64().or(m["messages"].as_f64()), span) {
        (Some(n), Some(sp)) if sp > 0.0 => Some(n / sp),
        _ => None,
    };
    Stats {
        rate,
        signal: m["local"]["signal"].as_f64(),
        noise: m["local"]["noise"].as_f64(),
    }
}

pub fn parse_aircraft(s: &str) -> Option<Snapshot> {
    let v: Value = serde_json::from_str(s).ok()?;
    let t = v.get("now")?.as_f64()?;
    let list = v.get("aircraft")?.as_array()?;
    let aircraft = list
        .iter()
        .filter_map(|a| {
            let hex = a.get("hex")?.as_str()?.trim_start_matches('~').to_string();
            let f = |k: &str| a.get(k).and_then(Value::as_f64);
            let (alt_ft, on_ground) = match a.get("alt_baro") {
                Some(Value::String(s)) if s == "ground" => (Some(0), true),
                Some(v) => (v.as_f64().map(|x| x as i64), false),
                None => (f("alt_geom").map(|x| x as i64), false),
            };
            Some(Aircraft {
                hex,
                flight: a.get("flight").and_then(Value::as_str).map(|s| s.trim().to_string()),
                alt_ft,
                on_ground,
                gs_kt: f("gs"),
                track: f("track").or(f("true_heading")),
                lat: f("lat"),
                lon: f("lon"),
                squawk: a.get("squawk").and_then(Value::as_str).map(str::to_string),
                last: t - f("seen").unwrap_or(0.0),
                last_pos: f("seen_pos").map(|sp| t - sp),
            })
        })
        .collect();
    Some(Snapshot { now: t, messages: v.get("messages").and_then(Value::as_u64), aircraft })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_sky_from_the_real_device() {
        // Captured from the uConsole indoors: readsb is up but hears nothing.
        let s = r#"{ "now" : 1794525597.000, "messages" : 2126274, "aircraft" : [ ] }"#;
        let snap = parse_aircraft(s).unwrap();
        assert_eq!(snap.messages, Some(2_126_274));
        assert!(snap.aircraft.is_empty());
    }

    #[test]
    fn aircraft_fields() {
        let s = r#"{"now":1000.0,"messages":5,"aircraft":[
          {"hex":"a1b2c3","flight":"SWA123  ","alt_baro":34000,"gs":451.2,"track":271.0,
           "lat":38.6,"lon":-95.4,"seen_pos":2.0,"seen":0.5,"rssi":-18.2,"squawk":"4521"},
          {"hex":"~2f0001","alt_baro":"ground","seen":12.0},
          {"flight":"NOHEX"}]}"#;
        let snap = parse_aircraft(s).unwrap();
        assert_eq!(snap.aircraft.len(), 2, "entry without hex is dropped");
        let a = &snap.aircraft[0];
        assert_eq!(a.label(), "SWA123");
        assert_eq!(a.alt_ft, Some(34000));
        assert_eq!(a.last_pos, Some(998.0));
        assert!((a.last - 999.5).abs() < 1e-9);
        let g = &snap.aircraft[1];
        assert!(g.on_ground);
        assert_eq!(g.hex, "2f0001");
        assert_eq!(g.label(), "2F0001");
    }

    #[test]
    fn stats_rate() {
        let s = r#"{"last1min":{"start":0.0,"end":60.0,"messages_valid":120,
                    "local":{"signal":-32.6,"noise":-33.0}}}"#;
        let st = parse_stats(s);
        assert_eq!(st.rate, Some(2.0));
        assert_eq!(st.signal, Some(-32.6));
    }

    #[test]
    fn receiver_position() {
        let s = r#"{ "refresh": 1000, "lat": 38.5, "lon": -95.5 }"#;
        assert_eq!(parse_receiver(s), Some((38.5, -95.5)));
    }
}
