//! Battery, temperature and Wi-Fi from sysfs/procfs. On machines without these
//! files (the Mac) every field just stays None.

use crate::state::{Shared, Sys};
use std::fs;
use std::thread;
use std::time::Duration;

pub fn spawn(state: Shared) {
    thread::spawn(move || loop {
        let s = read();
        state.lock().unwrap().sys = s;
        thread::sleep(Duration::from_secs(5));
    });
}

fn read_trim(p: &str) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

pub fn read() -> Sys {
    let mut s = Sys::default();
    if let Ok(dir) = fs::read_dir("/sys/class/power_supply") {
        for e in dir.flatten() {
            let p = e.path();
            let typ = read_trim(&format!("{}/type", p.display())).unwrap_or_default();
            if typ == "Battery" {
                s.battery = read_trim(&format!("{}/capacity", p.display())).and_then(|c| c.parse().ok());
                s.charging = read_trim(&format!("{}/status", p.display())).as_deref() == Some("Charging");
            } else if typ == "Mains" || typ == "USB" {
                s.on_ac |= read_trim(&format!("{}/online", p.display())).as_deref() == Some("1");
            }
        }
    }
    s.temp_c = read_trim("/sys/class/thermal/thermal_zone0/temp")
        .and_then(|t| t.parse::<f32>().ok())
        .map(|m| m / 1000.0);
    s.wifi = fs::read_to_string("/proc/net/wireless").ok().and_then(|t| parse_wireless(&t));
    s
}

/// First interface line of /proc/net/wireless: name and signal level in dBm.
pub fn parse_wireless(t: &str) -> Option<(String, i32)> {
    t.lines().skip(2).find_map(|l| {
        let (name, rest) = l.split_once(':')?;
        let level = rest.split_whitespace().nth(2)?.trim_end_matches('.');
        Some((name.trim().to_string(), level.parse::<f32>().ok()? as i32))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn wireless_from_the_real_device() {
        let t = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\n wlan0: 0000   64.  -46.  -256        0      0      0   1193      0        0\n";
        assert_eq!(super::parse_wireless(t), Some(("wlan0".into(), -46)));
    }
}
