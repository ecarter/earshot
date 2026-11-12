//! The slice of the Meshtastic protobufs earshot reads, written by hand.
//!
//! Field tags come from meshtastic/protobufs (mesh.proto, telemetry.proto).
//! prost skips fields not declared here, so only what the dashboard shows is
//! modelled. A oneof is just a set of fields on the wire, so its members appear
//! as plain optional fields.

use prost::Message;

#[derive(Clone, PartialEq, Message)]
pub struct FromRadio {
    #[prost(uint32, tag = "1")]
    pub id: u32,
    #[prost(message, optional, tag = "2")]
    pub packet: Option<MeshPacket>,
    #[prost(message, optional, tag = "3")]
    pub my_info: Option<MyNodeInfo>,
    #[prost(message, optional, tag = "4")]
    pub node_info: Option<NodeInfo>,
    #[prost(uint32, tag = "7")]
    pub config_complete_id: u32,
    #[prost(bool, tag = "8")]
    pub rebooted: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct ToRadio {
    #[prost(uint32, optional, tag = "3")]
    pub want_config_id: Option<u32>,
    #[prost(bool, optional, tag = "4")]
    pub disconnect: Option<bool>,
    #[prost(message, optional, tag = "7")]
    pub heartbeat: Option<Heartbeat>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Heartbeat {
    #[prost(uint32, tag = "1")]
    pub nonce: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct MeshPacket {
    #[prost(fixed32, tag = "1")]
    pub from: u32,
    #[prost(fixed32, tag = "2")]
    pub to: u32,
    #[prost(uint32, tag = "3")]
    pub channel: u32,
    #[prost(message, optional, tag = "4")]
    pub decoded: Option<Data>,
    #[prost(bytes = "vec", optional, tag = "5")]
    pub encrypted: Option<Vec<u8>>,
    #[prost(fixed32, tag = "6")]
    pub id: u32,
    #[prost(fixed32, optional, tag = "7")]
    pub rx_time: Option<u32>,
    #[prost(float, tag = "8")]
    pub rx_snr: f32,
    #[prost(uint32, tag = "9")]
    pub hop_limit: u32,
    #[prost(int32, optional, tag = "12")]
    pub rx_rssi: Option<i32>,
    #[prost(bool, tag = "14")]
    pub via_mqtt: bool,
    #[prost(uint32, tag = "15")]
    pub hop_start: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct Data {
    #[prost(int32, tag = "1")]
    pub portnum: i32,
    #[prost(bytes = "vec", tag = "2")]
    pub payload: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct MyNodeInfo {
    #[prost(uint32, tag = "1")]
    pub my_node_num: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct NodeInfo {
    #[prost(uint32, tag = "1")]
    pub num: u32,
    #[prost(message, optional, tag = "2")]
    pub user: Option<User>,
    #[prost(message, optional, tag = "3")]
    pub position: Option<Position>,
    #[prost(float, tag = "4")]
    pub snr: f32,
    #[prost(fixed32, tag = "5")]
    pub last_heard: u32,
    #[prost(message, optional, tag = "6")]
    pub device_metrics: Option<DeviceMetrics>,
    #[prost(bool, tag = "8")]
    pub via_mqtt: bool,
    #[prost(uint32, optional, tag = "9")]
    pub hops_away: Option<u32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct User {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub long_name: String,
    #[prost(string, tag = "3")]
    pub short_name: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct Position {
    #[prost(sfixed32, optional, tag = "1")]
    pub latitude_i: Option<i32>,
    #[prost(sfixed32, optional, tag = "2")]
    pub longitude_i: Option<i32>,
    #[prost(int32, optional, tag = "3")]
    pub altitude: Option<i32>,
}

impl Position {
    /// Degrees, or None for a missing or zeroed fix (firmware sends 0,0 for "none").
    pub fn degrees(&self) -> Option<(f64, f64)> {
        match (self.latitude_i, self.longitude_i) {
            (Some(la), Some(lo)) if la != 0 || lo != 0 => Some((la as f64 * 1e-7, lo as f64 * 1e-7)),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct DeviceMetrics {
    #[prost(uint32, optional, tag = "1")]
    pub battery_level: Option<u32>,
    #[prost(float, optional, tag = "2")]
    pub voltage: Option<f32>,
    #[prost(float, optional, tag = "3")]
    pub channel_utilization: Option<f32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Telemetry {
    #[prost(fixed32, tag = "1")]
    pub time: u32,
    #[prost(message, optional, tag = "2")]
    pub device_metrics: Option<DeviceMetrics>,
}

// PortNum values (portnums.proto).
pub const PORT_TEXT: i32 = 1;
pub const PORT_POSITION: i32 = 3;
pub const PORT_NODEINFO: i32 = 4;
pub const PORT_TELEMETRY: i32 = 67;

pub fn port_name(p: i32) -> &'static str {
    match p {
        1 => "text",
        3 => "position",
        4 => "nodeinfo",
        5 => "routing",
        6 => "admin",
        7 => "text*",
        8 => "waypoint",
        32 => "reply",
        67 => "telemetry",
        70 => "traceroute",
        71 => "neighbors",
        73 => "map",
        _ => "other",
    }
}

// ------------------------------------------------------------ stream framing

/// The TCP/serial stream API wraps each protobuf as 0x94 0xC3 <len hi> <len lo> <bytes>.
pub const START1: u8 = 0x94;
pub const START2: u8 = 0xC3;
pub const MAX_FRAME: usize = 512;

pub fn frame(msg: &ToRadio) -> Vec<u8> {
    let body = msg.encode_to_vec();
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&[START1, START2, (body.len() >> 8) as u8, body.len() as u8]);
    out.extend_from_slice(&body);
    out
}

/// Splits a byte stream into frame payloads, resyncing past anything that is
/// not a frame (the firmware can interleave plain debug text).
#[derive(Default)]
pub struct Deframer {
    buf: Vec<u8>,
}

impl Deframer {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            match self.buf.iter().position(|&b| b == START1) {
                None => {
                    self.buf.clear();
                    break;
                }
                Some(i) => {
                    self.buf.drain(..i);
                }
            }
            if self.buf.len() < 4 {
                break;
            }
            if self.buf[1] != START2 {
                self.buf.drain(..1);
                continue;
            }
            let len = ((self.buf[2] as usize) << 8) | self.buf[3] as usize;
            if len > MAX_FRAME {
                self.buf.drain(..1);
                continue;
            }
            if self.buf.len() < 4 + len {
                break;
            }
            out.push(self.buf[4..4 + len].to_vec());
            self.buf.drain(..4 + len);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                break;
            }
            out.push(b | 0x80);
        }
    }

    /// Bytes built by hand from the wire format, independent of the prost derive.
    fn my_info_bytes(num: u32) -> Vec<u8> {
        let mut inner = vec![0x08]; // field 1, varint
        varint(num as u64, &mut inner);
        let mut outer = vec![0x1a, inner.len() as u8]; // field 3, length-delimited
        outer.extend(inner);
        outer
    }

    #[test]
    fn decodes_hand_built_my_info() {
        let m = FromRadio::decode(&my_info_bytes(3_000_000_001)[..]).unwrap();
        assert_eq!(m.my_info.unwrap().my_node_num, 3_000_000_001);
        assert!(m.node_info.is_none());
    }

    #[test]
    fn decodes_node_info_and_skips_unknown_fields() {
        // NodeInfo{num=0x01020304, user{long_name="Roof"}, last_heard=1000}
        // plus an unknown field 30 (varint) that must be skipped.
        let mut user = vec![0x12, 4];
        user.extend(b"Roof");
        let mut ni = vec![0x08];
        varint(0x0102_0304, &mut ni);
        ni.push(0x12);
        ni.push(user.len() as u8);
        ni.extend(&user);
        ni.push(0x2d); // field 5, fixed32
        ni.extend(1000u32.to_le_bytes());
        ni.extend([0xf0, 0x01, 0x07]); // field 30 varint 7
        let mut fr = vec![0x22, ni.len() as u8];
        fr.extend(ni);
        let m = FromRadio::decode(&fr[..]).unwrap();
        let n = m.node_info.unwrap();
        assert_eq!(n.num, 0x0102_0304);
        assert_eq!(n.user.unwrap().long_name, "Roof");
        assert_eq!(n.last_heard, 1000);
    }

    #[test]
    fn position_zero_means_none() {
        let p = Position { latitude_i: Some(0), longitude_i: Some(0), altitude: None };
        assert!(p.degrees().is_none());
        let p = Position { latitude_i: Some(389_717_000), longitude_i: Some(-952_353_000), altitude: None };
        let (la, lo) = p.degrees().unwrap();
        assert!((la - 38.9717).abs() < 1e-6 && (lo + 95.2353).abs() < 1e-6);
    }

    #[test]
    fn deframer_handles_split_and_noise() {
        let a = my_info_bytes(1);
        let b = my_info_bytes(2);
        let mut stream = b"debug text \x94 junk".to_vec();
        for p in [&a, &b] {
            stream.extend([START1, START2, 0, p.len() as u8]);
            stream.extend(p.iter());
        }
        let mut d = Deframer::default();
        let mut got = Vec::new();
        for chunk in stream.chunks(3) {
            got.extend(d.push(chunk));
        }
        assert_eq!(got, vec![a, b]);
    }

    #[test]
    fn deframer_rejects_oversize_length() {
        let mut d = Deframer::default();
        // Claims 0xffff bytes: must resync, not wait forever.
        let mut s = vec![START1, START2, 0xff, 0xff];
        let p = my_info_bytes(9);
        s.extend([START1, START2, 0, p.len() as u8]);
        s.extend(&p);
        assert_eq!(d.push(&s), vec![p]);
    }

    #[test]
    fn frame_roundtrip() {
        let msg = ToRadio { want_config_id: Some(42), ..Default::default() };
        let f = frame(&msg);
        assert_eq!(&f[..2], &[START1, START2]);
        let mut d = Deframer::default();
        let got = d.push(&f);
        assert_eq!(ToRadio::decode(&got[0][..]).unwrap().want_config_id, Some(42));
    }
}
