//! GNSS from gpsd's JSON protocol (TCP 2947). gpsd is socket-activated on the
//! uConsole, so connecting is what starts it.

use crate::state::{now, Link, Sat, Shared};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

pub fn spawn(state: Shared, addr: String) {
    thread::spawn(move || loop {
        let err = match run(&state, &addr) {
            Ok(()) => "gpsd closed the connection".to_string(),
            Err(e) => e.to_string(),
        };
        state.lock().unwrap().gnss.link = Link::Down(err);
        thread::sleep(Duration::from_secs(5));
    });
}

fn run(state: &Shared, addr: &str) -> std::io::Result<()> {
    let mut s = TcpStream::connect(addr)?;
    s.write_all(b"?WATCH={\"enable\":true,\"json\":true};\n")?;
    state.lock().unwrap().gnss.link = Link::Up;
    for line in BufReader::new(s).lines() {
        let line = line?;
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            apply(state, &v);
        }
    }
    Ok(())
}

pub fn apply(state: &Shared, v: &Value) {
    let mut g = state.lock().unwrap();
    let n = &mut g.gnss;
    match v["class"].as_str() {
        Some("TPV") => {
            n.mode = v["mode"].as_u64().unwrap_or(0) as u8;
            n.lat = v["lat"].as_f64();
            n.lon = v["lon"].as_f64();
            n.alt_m = v["altHAE"].as_f64().or(v["alt"].as_f64());
            n.last_tpv = Some(now());
            if let Some(d) = v["device"].as_str() {
                n.device = Some(d.to_string());
            }
        }
        Some("SKY") => {
            if let Some(h) = v["hdop"].as_f64() {
                n.hdop = Some(h);
            }
            // A SKY without a satellites array is a DOP-only update; keep the list.
            if let Some(list) = v["satellites"].as_array() {
                n.sats = list
                    .iter()
                    .filter_map(|s| {
                        Some(Sat {
                            prn: s["PRN"].as_i64()? as i32,
                            gnss: s["gnssid"].as_i64(),
                            el: s["el"].as_f64(),
                            az: s["az"].as_f64(),
                            ss: s["ss"].as_f64(),
                            used: s["used"].as_bool().unwrap_or(false),
                        })
                    })
                    .collect();
            }
        }
        _ => {}
    }
}

pub fn constellation(id: Option<i64>) -> &'static str {
    match id {
        Some(0) => "GPS",
        Some(1) => "SBAS",
        Some(2) => "Galileo",
        Some(3) => "BeiDou",
        Some(5) => "QZSS",
        Some(6) => "GLONASS",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::State;

    #[test]
    fn real_no_fix_lines() {
        // Captured from the uConsole: receiver talks but has no fix.
        let st = State::new_shared("t".into(), false, None);
        for l in [
            r#"{"class":"TPV","device":"/dev/ttyS0","mode":1}"#,
            r#"{"class":"SKY","device":"/dev/ttyS0","hdop":25.50,"pdop":25.50}"#,
        ] {
            apply(&st, &serde_json::from_str(l).unwrap());
        }
        let g = st.lock().unwrap();
        assert_eq!(g.gnss.mode, 1);
        assert_eq!(g.gnss.hdop, Some(25.5));
        assert!(g.gnss.sats.is_empty());
        assert!(g.home().is_none(), "no fix must not become home");
    }

    #[test]
    fn sky_keeps_sats_across_dop_only_updates() {
        let st = State::new_shared("t".into(), false, None);
        let full = r#"{"class":"SKY","satellites":[{"PRN":12,"gnssid":0,"el":40,"az":120,"ss":33,"used":true},{"PRN":70,"gnssid":6,"ss":20,"used":false}]}"#;
        apply(&st, &serde_json::from_str(full).unwrap());
        apply(&st, &serde_json::from_str(r#"{"class":"SKY","hdop":1.2}"#).unwrap());
        let g = st.lock().unwrap();
        assert_eq!(g.gnss.sats.len(), 2);
        assert!(g.gnss.sats[0].used && !g.gnss.sats[1].used);
    }

    #[test]
    fn fix_becomes_home() {
        let st = State::new_shared("t".into(), false, None);
        apply(&st, &serde_json::from_str(r#"{"class":"TPV","mode":3,"lat":38.1,"lon":-95.2}"#).unwrap());
        let h = st.lock().unwrap().home().unwrap();
        assert_eq!((h.lat, h.lon), (38.1, -95.2));
    }
}
