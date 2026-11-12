//! Meshtastic over the stream API (meshtasticd TCP 4403).
//!
//! On connect we ask for the config (want_config_id), which replays our node,
//! the whole node DB and the radio config; after that the daemon streams every
//! packet it hears. A heartbeat keeps idle connections open.

use crate::proto::{self, Deframer, FromRadio, Heartbeat, MeshPacket, Position, Telemetry, ToRadio, User};
use crate::state::{now, Link, Shared, Traffic};
use prost::Message;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::thread;
use std::time::{Duration, Instant};

const HEARTBEAT: Duration = Duration::from_secs(60);
const SKEW_WARN: f64 = 300.0;

pub fn spawn(state: Shared, addr: String) {
    thread::spawn(move || loop {
        let err = match run(&state, &addr) {
            Ok(()) => "meshtasticd closed the connection".to_string(),
            Err(e) => e.to_string(),
        };
        {
            let mut g = state.lock().unwrap();
            g.mesh.link = Link::Down(err);
            g.mesh.config_done = false;
        }
        thread::sleep(Duration::from_secs(10));
    });
}

fn run(state: &Shared, addr: &str) -> std::io::Result<()> {
    let sock = addr
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::new(ErrorKind::NotFound, "no address"))?;
    let mut s = TcpStream::connect_timeout(&sock, Duration::from_secs(5))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let nonce = (now() * 1000.0) as u64 as u32 | 1;
    s.write_all(&proto::frame(&ToRadio { want_config_id: Some(nonce), ..Default::default() }))?;
    state.lock().unwrap().mesh.link = Link::Connecting;

    let mut de = Deframer::default();
    let mut buf = [0u8; 4096];
    let mut last_beat = Instant::now();
    loop {
        match s.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                for f in de.push(&buf[..n]) {
                    if let Ok(m) = FromRadio::decode(&f[..]) {
                        apply(state, m, nonce);
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(e),
        }
        if last_beat.elapsed() >= HEARTBEAT {
            let hb = ToRadio { heartbeat: Some(Heartbeat { nonce: 0 }), ..Default::default() };
            s.write_all(&proto::frame(&hb))?;
            last_beat = Instant::now();
        }
    }
}

pub fn apply(state: &Shared, m: FromRadio, nonce: u32) {
    let mut g = state.lock().unwrap();
    let mesh = &mut g.mesh;
    if let Some(mi) = m.my_info {
        mesh.my_num = Some(mi.my_node_num);
    }
    if let Some(ni) = m.node_info {
        let n = mesh.node_mut(ni.num);
        if let Some(u) = ni.user {
            n.long_name = u.long_name;
            n.short_name = u.short_name;
        }
        if let Some((la, lo)) = ni.position.as_ref().and_then(Position::degrees) {
            n.lat = Some(la);
            n.lon = Some(lo);
        }
        if ni.snr != 0.0 {
            n.snr = Some(ni.snr);
        }
        if ni.last_heard > 0 {
            n.last_heard = ni.last_heard as f64;
        }
        if ni.hops_away.is_some() {
            n.hops = ni.hops_away;
        }
        if let Some(b) = ni.device_metrics.and_then(|d| d.battery_level) {
            n.battery = Some(b);
        }
        n.via_mqtt = ni.via_mqtt;
    }
    if m.config_complete_id != 0 && m.config_complete_id == nonce {
        mesh.config_done = true;
        mesh.link = Link::Up;
    }
    if let Some(p) = m.packet {
        packet(mesh, p);
    }
}

fn packet(mesh: &mut crate::state::Mesh, p: MeshPacket) {
    mesh.packets += 1;
    // Live packets arrive as they are heard, so stamp them with our own clock.
    // meshtasticd's rx_time cannot be trusted: on the uConsole its 32-bit
    // millisecond clock wrapped after 49.7 days of uptime and every packet came
    // stamped 49.7 days in the past. Keep the difference so the UI can say so.
    let at = now();
    mesh.clock_skew = p
        .rx_time
        .filter(|&t| t > 0)
        .map(|t| at - t as f64)
        .filter(|s| s.abs() > SKEW_WARN);
    let hops = p.hop_start.checked_sub(p.hop_limit).filter(|_| p.hop_start > 0);
    {
        let n = mesh.node_mut(p.from);
        n.last_heard = n.last_heard.max(at);
        if p.rx_snr != 0.0 {
            n.snr = Some(p.rx_snr);
        }
        if hops.is_some() {
            n.hops = hops;
        }
        n.via_mqtt = p.via_mqtt;
    }
    let Some(d) = p.decoded else {
        mesh.log(Traffic { at, from: p.from, kind: "encrypted", text: String::new() });
        return;
    };
    let text = match d.portnum {
        proto::PORT_TEXT => String::from_utf8_lossy(&d.payload).into_owned(),
        proto::PORT_POSITION => match Position::decode(&d.payload[..]).ok().and_then(|x| x.degrees()) {
            Some((la, lo)) => {
                let n = mesh.node_mut(p.from);
                n.lat = Some(la);
                n.lon = Some(lo);
                format!("{la:.4}, {lo:.4}")
            }
            None => String::new(),
        },
        proto::PORT_NODEINFO => match User::decode(&d.payload[..]) {
            Ok(u) => {
                let n = mesh.node_mut(p.from);
                n.long_name = u.long_name.clone();
                n.short_name = u.short_name;
                u.long_name
            }
            Err(_) => String::new(),
        },
        proto::PORT_TELEMETRY => match Telemetry::decode(&d.payload[..]).ok().and_then(|t| t.device_metrics) {
            Some(dm) => {
                if let Some(b) = dm.battery_level {
                    mesh.node_mut(p.from).battery = Some(b);
                }
                match (dm.battery_level, dm.channel_utilization) {
                    (Some(b), Some(cu)) => format!("batt {} · ch {cu:.1}%", batt(b)),
                    (Some(b), None) => format!("batt {}", batt(b)),
                    (None, Some(cu)) => format!("ch {cu:.1}%"),
                    _ => String::new(),
                }
            }
            None => String::new(),
        },
        _ => String::new(),
    };
    mesh.log(Traffic { at, from: p.from, kind: proto::port_name(d.portnum), text });
}

/// Meshtastic reports 101 for "on external power".
pub fn batt(b: u32) -> String {
    if b > 100 { "ext".into() } else { format!("{b}%") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Data, NodeInfo};
    use crate::state::State;

    #[test]
    fn text_packet_updates_node_and_traffic() {
        let st = State::new_shared("t".into(), false, None);
        let p = MeshPacket {
            from: 7,
            rx_time: Some(5000),
            rx_snr: -4.5,
            hop_start: 3,
            hop_limit: 1,
            decoded: Some(Data { portnum: proto::PORT_TEXT, payload: b"hello".to_vec() }),
            ..Default::default()
        };
        apply(&st, FromRadio { packet: Some(p), ..Default::default() }, 1);
        let g = st.lock().unwrap();
        let n = &g.mesh.nodes[&7];
        assert!(now() - n.last_heard < 5.0, "live packets use local arrival time");
        assert!(g.mesh.clock_skew.unwrap() > 1e9, "rx_time 5000 is decades behind");
        assert_eq!(n.hops, Some(2));
        assert_eq!(n.snr, Some(-4.5));
        let t = g.mesh.traffic.back().unwrap();
        assert_eq!((t.kind, t.text.as_str()), ("text", "hello"));
    }

    #[test]
    fn small_skew_is_not_reported() {
        let st = State::new_shared("t".into(), false, None);
        let p = MeshPacket { from: 1, rx_time: Some(now() as u32 - 2), ..Default::default() };
        apply(&st, FromRadio { packet: Some(p), ..Default::default() }, 1);
        assert!(st.lock().unwrap().mesh.clock_skew.is_none());
    }

    #[test]
    fn config_complete_needs_our_nonce() {
        let st = State::new_shared("t".into(), false, None);
        apply(&st, FromRadio { config_complete_id: 99, ..Default::default() }, 42);
        assert!(!st.lock().unwrap().mesh.config_done);
        apply(&st, FromRadio { config_complete_id: 42, ..Default::default() }, 42);
        assert!(st.lock().unwrap().mesh.config_done);
    }

    #[test]
    fn node_db_entry_keeps_older_fields_when_absent() {
        let st = State::new_shared("t".into(), false, None);
        let full = NodeInfo {
            num: 3,
            user: Some(User { long_name: "Roof".into(), short_name: "RF".into(), ..Default::default() }),
            snr: 6.0,
            last_heard: 100,
            hops_away: Some(1),
            ..Default::default()
        };
        apply(&st, FromRadio { node_info: Some(full), ..Default::default() }, 0);
        apply(&st, FromRadio { node_info: Some(NodeInfo { num: 3, ..Default::default() }), ..Default::default() }, 0);
        let g = st.lock().unwrap();
        let n = &g.mesh.nodes[&3];
        assert_eq!(n.name(), "Roof");
        assert_eq!(n.snr, Some(6.0));
        assert_eq!(n.hops, Some(1));
    }

    #[test]
    fn battery_101_is_external_power() {
        assert_eq!(batt(101), "ext");
        assert_eq!(batt(55), "55%");
    }
}
