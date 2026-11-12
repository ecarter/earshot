//! Synthetic sky for working on the UI away from the radios. Everything here is
//! invented: a neutral home point, made-up callsigns and node names.

use crate::state::{now, Aircraft, Link, Node, Sat, Shared, Sys, Traffic};
use std::thread;
use std::time::Duration;

pub const HOME: (f64, f64) = (38.9717, -95.2353);

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
    fn pick<'a>(&mut self, xs: &'a [&'a str]) -> &'a str {
        xs[(self.next() * xs.len() as f64) as usize % xs.len()]
    }
}

struct Plane {
    hex: String,
    flight: String,
    lat: f64,
    lon: f64,
    track: f64,
    gs: f64,
    alt: i64,
    has_pos: bool,
}

fn spawn_plane(r: &mut Rng, i: usize) -> Plane {
    let d = r.range(8.0, 170.0) / 69.0;
    let b = r.range(0.0, std::f64::consts::TAU);
    let prefixes = ["DAL", "SWA", "UAL", "AAL", "FDX", "N", "ENY", "SKW"];
    let p = r.pick(&prefixes).to_string();
    let flight = if p == "N" {
        format!("N{}{}", 100 + (r.next() * 899.0) as u32, ["AB", "KT", "Q", "RX"][i % 4])
    } else {
        format!("{p}{}", 100 + (r.next() * 3800.0) as u32)
    };
    Plane {
        hex: format!("{:06x}", 0xa00000 + (r.next() * 0xfffff as f64) as u32),
        flight,
        lat: HOME.0 + d * b.cos(),
        lon: HOME.1 + d * b.sin() / HOME.0.to_radians().cos(),
        track: r.range(0.0, 360.0),
        gs: r.range(180.0, 490.0),
        alt: (r.range(4.0, 39.0) * 1000.0) as i64 / 100 * 100,
        has_pos: i % 7 != 6,
    }
}

pub fn spawn(state: Shared) {
    thread::spawn(move || {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15);
        let mut planes: Vec<Plane> = (0..11).map(|i| spawn_plane(&mut r, i)).collect();
        let names = [
            ("Ridge Relay", "RDG"), ("Kiln", "KILN"), ("Lantern 2", "LT2"), ("Hollow Oak", "OAK"),
            ("Water Tower", "WTR"), ("Pocket", "PKT"), ("Barn Roof", "BARN"), ("Tin Can", "TIN"),
            ("Mile 14", "M14"), ("Bluestem", "BLU"), ("Crane", "CRN"), ("Fieldstone", "FLD"),
            ("Heron", "HRN"), ("Switchyard", "SWY"), ("Low Bridge", "LBR"), ("Quarry", "QRY"),
            ("Kite", "KITE"), ("Larkspur", "LRK"), ("Depot", "DPT"), ("Sycamore", "SYC"),
        ];
        let t0 = now();
        {
            let mut g = state.lock().unwrap();
            g.adsb.receiver = Some(HOME);
            g.adsb.link = Link::Up;
            g.gnss.link = Link::Up;
            g.gnss.device = Some("demo".into());
            g.mesh.link = Link::Up;
            g.mesh.config_done = true;
            g.mesh.my_num = Some(0x5eed_0001);
            g.mesh.nodes.insert(0x5eed_0001, Node {
                num: 0x5eed_0001, long_name: "Demo Handheld".into(), short_name: "DEMO".into(),
                lat: Some(HOME.0), lon: Some(HOME.1), last_heard: t0, battery: Some(76), ..Default::default()
            });
            for (i, (long, short)) in names.iter().enumerate() {
                let d = r.range(0.3, 32.0) / 69.0;
                let b = r.range(0.0, std::f64::consts::TAU);
                let has_pos = i % 4 != 3;
                let num = 0x1000_0000 + i as u32 * 0x111;
                g.mesh.nodes.insert(num, Node {
                    num,
                    long_name: long.to_string(),
                    short_name: short.to_string(),
                    lat: has_pos.then(|| HOME.0 + d * b.cos()),
                    lon: has_pos.then(|| HOME.1 + d * b.sin() / HOME.0.to_radians().cos()),
                    snr: Some(r.range(-15.0, 9.0) as f32),
                    last_heard: t0 - r.range(5.0, 40.0 * 3600.0).powf(1.0),
                    hops: Some((r.next() * 4.0) as u32),
                    battery: Some(if i % 5 == 0 { 101 } else { (r.range(12.0, 100.0)) as u32 }),
                    via_mqtt: false,
                });
            }
            g.gnss.sats = (0..13)
                .map(|i| Sat {
                    prn: [2, 5, 7, 12, 13, 15, 18, 20, 25, 29, 66, 75, 82][i],
                    gnss: Some(if i >= 10 { 6 } else { 0 }),
                    el: Some(r.range(8.0, 85.0)),
                    az: Some(r.range(0.0, 360.0)),
                    ss: Some(r.range(18.0, 44.0)),
                    used: i % 3 != 2,
                })
                .collect();
        }
        let texts = ["anyone on tonight?", "copy, 2 hops here", "testing new antenna", "good morning mesh",
                     "relay is back up", "rain moving in from the west"];
        let mut step = 0u64;
        loop {
            let t = now();
            let mut g = state.lock().unwrap();
            for (i, p) in planes.iter_mut().enumerate() {
                let dist = p.gs / 3600.0 / 69.0;
                p.lat += dist * p.track.to_radians().cos();
                p.lon += dist * p.track.to_radians().sin() / p.lat.to_radians().cos();
                if crate::geo::distance_mi(HOME.0, HOME.1, p.lat, p.lon) > 200.0 {
                    *p = spawn_plane(&mut r, i);
                    g.adsb.trails.remove(&p.hex);
                }
            }
            g.adsb.aircraft = planes
                .iter()
                .enumerate()
                .map(|(i, p)| Aircraft {
                    hex: p.hex.clone(),
                    flight: Some(p.flight.clone()),
                    alt_ft: Some(p.alt),
                    on_ground: false,
                    gs_kt: Some(p.gs),
                    track: Some(p.track),
                    lat: p.has_pos.then_some(p.lat),
                    lon: p.has_pos.then_some(p.lon),
                    squawk: None,
                    last: t - (i as f64 * 7.3) % 45.0,
                    last_pos: p.has_pos.then_some(t),
                })
                .collect();
            for p in planes.iter().filter(|p| p.has_pos) {
                g.adsb.push_trail(&p.hex, p.lat, p.lon, t);
            }
            g.adsb.updated = Some(t);
            g.adsb.messages_total = Some(1_200_000 + step * 37);
            g.adsb.msg_rate = Some(31.0 + (step as f64 * 0.3).sin() * 6.0);
            g.adsb.signal_db = Some(-18.4);
            g.adsb.noise_db = Some(-31.2);
            g.gnss.mode = 3;
            g.gnss.lat = Some(HOME.0);
            g.gnss.lon = Some(HOME.1);
            g.gnss.alt_m = Some(262.0);
            g.gnss.hdop = Some(0.9);
            g.gnss.last_tpv = Some(t);
            for s in g.gnss.sats.iter_mut() {
                if let Some(az) = s.az.as_mut() {
                    *az = (*az + 0.02) % 360.0;
                }
            }
            if step % 4 == 0 {
                let keys: Vec<u32> = g.mesh.nodes.keys().copied().filter(|&k| k != 0x5eed_0001).collect();
                let mut keys = keys;
                keys.sort();
                let from = keys[(r.next() * keys.len() as f64) as usize % keys.len()];
                let kind = ["text", "position", "telemetry", "nodeinfo", "telemetry"][(r.next() * 5.0) as usize % 5];
                let text = match kind {
                    "text" => r.pick(&texts).to_string(),
                    "telemetry" => format!("batt {}% · ch {:.1}%", (r.range(20.0, 99.0)) as u32, r.range(2.0, 14.0)),
                    "position" => "position update".into(),
                    _ => g.mesh.nodes[&from].long_name.clone(),
                };
                let n = g.mesh.node_mut(from);
                n.last_heard = t;
                n.snr = Some(r.range(-14.0, 8.0) as f32);
                g.mesh.packets += 1;
                g.mesh.log(Traffic { at: t, from, kind, text });
            }
            g.sys = Sys { battery: Some(76), charging: false, on_ac: false, temp_c: Some(47.5), wifi: Some(("wlan0".into(), -52)) };
            drop(g);
            step += 1;
            thread::sleep(Duration::from_secs(1));
        }
    });
}
