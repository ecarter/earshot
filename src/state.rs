//! Everything the sources know, shared behind one mutex.
//!
//! Times are unix epoch seconds (f64) throughout, so "how long ago" is always
//! `now() - t` no matter which radio reported it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Shared = Arc<Mutex<State>>;

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Connection state of one source, shown in its panel title.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Link {
    #[default]
    Connecting,
    Up,
    Down(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HomeSource {
    Gps,
    Readsb,
    Mesh,
    Flag,
    Demo,
}

impl HomeSource {
    pub fn label(self) -> &'static str {
        match self {
            HomeSource::Gps => "gps fix",
            HomeSource::Readsb => "readsb",
            HomeSource::Mesh => "mesh node",
            HomeSource::Flag => "--home",
            HomeSource::Demo => "demo",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Home {
    pub lat: f64,
    pub lon: f64,
    pub source: HomeSource,
}

#[derive(Default)]
pub struct State {
    pub demo: bool,
    pub host: String,
    pub adsb: Adsb,
    pub gnss: Gnss,
    pub mesh: Mesh,
    pub sys: Sys,
    /// Fixed home from --home; beats everything else.
    pub home_flag: Option<(f64, f64)>,
}

impl State {
    pub fn new_shared(host: String, demo: bool, home_flag: Option<(f64, f64)>) -> Shared {
        Arc::new(Mutex::new(State {
            demo,
            host,
            home_flag,
            ..Default::default()
        }))
    }

    /// Where "here" is: --home, then a live GPS fix, then readsb's configured
    /// receiver position, then our own mesh node's position.
    pub fn home(&self) -> Option<Home> {
        if let Some((lat, lon)) = self.home_flag {
            let source = if self.demo { HomeSource::Demo } else { HomeSource::Flag };
            return Some(Home { lat, lon, source });
        }
        if self.gnss.mode >= 2 {
            if let (Some(lat), Some(lon)) = (self.gnss.lat, self.gnss.lon) {
                return Some(Home { lat, lon, source: HomeSource::Gps });
            }
        }
        if let Some((lat, lon)) = self.adsb.receiver {
            return Some(Home { lat, lon, source: HomeSource::Readsb });
        }
        let me = self.mesh.my_num.and_then(|n| self.mesh.nodes.get(&n));
        if let Some(Node { lat: Some(lat), lon: Some(lon), .. }) = me {
            return Some(Home { lat: *lat, lon: *lon, source: HomeSource::Mesh });
        }
        None
    }
}

// ---------------------------------------------------------------- ADS-B

#[derive(Clone, Debug, Default)]
pub struct Aircraft {
    pub hex: String,
    pub flight: Option<String>,
    pub alt_ft: Option<i64>,
    pub on_ground: bool,
    pub gs_kt: Option<f64>,
    pub track: Option<f64>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub squawk: Option<String>,
    /// Epoch of the last message of any kind.
    pub last: f64,
    /// Epoch of the last position.
    pub last_pos: Option<f64>,
}

impl Aircraft {
    pub fn label(&self) -> String {
        self.flight
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.hex.to_uppercase())
    }
}

#[derive(Default)]
pub struct Adsb {
    pub link: Link,
    pub aircraft: Vec<Aircraft>,
    /// Recent positions per hex, oldest first: (lat, lon, epoch).
    pub trails: HashMap<String, VecDeque<(f64, f64, f64)>>,
    pub receiver: Option<(f64, f64)>,
    pub messages_total: Option<u64>,
    pub msg_rate: Option<f64>,
    pub signal_db: Option<f64>,
    pub noise_db: Option<f64>,
    /// Epoch readsb last wrote aircraft.json.
    pub updated: Option<f64>,
}

pub const TRAIL_LEN: usize = 90;

impl Adsb {
    pub fn push_trail(&mut self, hex: &str, lat: f64, lon: f64, t: f64) {
        let trail = self.trails.entry(hex.to_string()).or_default();
        if trail.back().is_some_and(|&(la, lo, _)| la == lat && lo == lon) {
            return;
        }
        trail.push_back((lat, lon, t));
        while trail.len() > TRAIL_LEN {
            trail.pop_front();
        }
    }

    /// Drop trails for aircraft readsb no longer lists.
    pub fn prune_trails(&mut self) {
        let live: std::collections::HashSet<&str> =
            self.aircraft.iter().map(|a| a.hex.as_str()).collect();
        self.trails.retain(|k, _| live.contains(k.as_str()));
    }
}

// ---------------------------------------------------------------- GNSS

#[derive(Clone, Debug)]
pub struct Sat {
    pub prn: i32,
    pub gnss: Option<i64>,
    pub el: Option<f64>,
    pub az: Option<f64>,
    pub ss: Option<f64>,
    pub used: bool,
}

#[derive(Default)]
pub struct Gnss {
    pub link: Link,
    pub device: Option<String>,
    /// gpsd TPV mode: 0 unknown, 1 no fix, 2 = 2D, 3 = 3D.
    pub mode: u8,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub alt_m: Option<f64>,
    pub hdop: Option<f64>,
    pub sats: Vec<Sat>,
    pub last_tpv: Option<f64>,
}

// ---------------------------------------------------------------- mesh

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub num: u32,
    pub long_name: String,
    pub short_name: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub snr: Option<f32>,
    /// Epoch, 0 if never heard.
    pub last_heard: f64,
    pub hops: Option<u32>,
    pub battery: Option<u32>,
    pub via_mqtt: bool,
}

impl Node {
    pub fn name(&self) -> String {
        if !self.long_name.trim().is_empty() {
            self.long_name.trim().to_string()
        } else {
            format!("!{:08x}", self.num)
        }
    }
    pub fn short(&self) -> String {
        if !self.short_name.trim().is_empty() {
            self.short_name.trim().to_string()
        } else {
            format!("{:04x}", self.num & 0xffff)
        }
    }
}

#[derive(Clone, Debug)]
pub struct Traffic {
    pub at: f64,
    pub from: u32,
    pub kind: &'static str,
    pub text: String,
}

pub const TRAFFIC_LEN: usize = 200;

#[derive(Default)]
pub struct Mesh {
    pub link: Link,
    pub my_num: Option<u32>,
    pub nodes: HashMap<u32, Node>,
    pub traffic: VecDeque<Traffic>,
    pub config_done: bool,
    pub packets: u64,
    /// Local clock minus meshtasticd's rx_time on the latest packet, when the
    /// two disagree by more than a few minutes (seconds; positive = daemon behind).
    pub clock_skew: Option<f64>,
}

impl Mesh {
    pub fn log(&mut self, t: Traffic) {
        self.traffic.push_back(t);
        while self.traffic.len() > TRAFFIC_LEN {
            self.traffic.pop_front();
        }
    }
    pub fn node_mut(&mut self, num: u32) -> &mut Node {
        self.nodes.entry(num).or_insert_with(|| Node { num, ..Default::default() })
    }
    pub fn short_of(&self, num: u32) -> String {
        self.nodes
            .get(&num)
            .map(Node::short)
            .unwrap_or_else(|| format!("{:04x}", num & 0xffff))
    }
}

// ---------------------------------------------------------------- system

#[derive(Default, Clone)]
pub struct Sys {
    pub battery: Option<u8>,
    pub charging: bool,
    pub on_ac: bool,
    pub temp_c: Option<f32>,
    pub wifi: Option<(String, i32)>,
}
