# earshot

Everything this machine's radios can hear, on one terminal screen. Built for the
uConsole (CM4, AIO V2 board), where three receivers share one handheld:

| Band | Radio | Source |
|---|---|---|
| 906 MHz | LoRa (SX1262) | `meshtasticd` stream API, TCP 4403 |
| 1090 MHz | ADS-B (RTL-SDR) | `readsb` JSON in `/run/readsb` |
| 1575 MHz | GNSS | `gpsd` JSON, TCP 2947 |

Aircraft and mesh nodes share one **scope** centred on home, on a log distance
scale, so a node one mile away and an airliner 200 miles out fit the same picture.
Around it: the aircraft list, the mesh node list, live mesh traffic, a GNSS sky
plot, and battery, temperature and Wi-Fi in the header.

![earshot --demo in a 1024x768 terminal: a log-scale scope (100 mi) with aircraft
callsigns in green and mesh nodes in amber around home; ADS-B table of 11 aircraft;
LoRa mesh table with hops, SNR, distance, battery and last heard; GNSS sky plot with a
3D fix; mesh traffic log](docs/screenshot.jpg)

*`earshot --demo`, captured from a real terminal (foot) on the uConsole's 1024x768 HDMI
monitor.*

## The colour rule

One rule runs through every panel:

- **hue = which radio heard it**, ordered by frequency, warm to cool: LoRa amber,
  ADS-B green, GNSS blue.
- **brightness = how recently it was heard.** Fresh is full brightness and
  fades to a floor (planes over about 20 s, mesh nodes over about an hour).
  Satellites are always "now", so for them brightness is signal strength.

Borders, labels and range rings stay grey, so only heard things carry colour.

## Run

```
earshot                 # all three sources on localhost
earshot --demo          # invented data, for working on the UI anywhere
earshot --help
```

Keys: `q` quit · `+`/`-` range · `tab` focus · `↑↓` scroll · `1`-`5` one panel ·
`0` all panels · `u` miles/km. Below 100×24 it shows one panel at a time:

![earshot --demo in a small terminal (large font on the same monitor): only the scope,
with aircraft and mesh nodes around home on a 100 mi log scale](docs/compact.jpg)

Each source runs on its own thread and reconnects on its own. A source that is
missing shows why in its panel title. A stale `aircraft.json` (readsb stopped,
usually because `sdr-app` lent the dongle to another program) is called out.

Home is, in order: `--home LAT,LON`, a live GPS fix, readsb's configured receiver
position, then our own mesh node's position.

## Checks

```
cargo test
earshot --snapshot 150x40 --wait 10 --html /tmp/frame.html
```

`--snapshot` lets the sources run, renders one frame to stdout as text, and with
`--html` writes it in colour too. It works over ssh with no terminal.

## Build and deploy to the uConsole

```
cargo zigbuild --release --target aarch64-unknown-linux-gnu
scp target/aarch64-unknown-linux-gnu/release/earshot uconsole:.local/bin/earshot
```

Needs `rustup target add aarch64-unknown-linux-gnu`, `zig` and `cargo-zigbuild`.
The release binary is under 1 MB and needs only glibc.

## Notes

- **meshtasticd's stream API serves one client at a time.** If another program
  holds TCP 4403, the mesh panels say the daemon closed the connection.
- **meshtasticd's clock can be wrong.** On the uConsole, after 56 days of uptime
  its 32-bit millisecond clock had wrapped (2^32 ms = 49.7 days) and every packet
  arrived stamped 49.7 days in the past, so node "last heard" times stopped
  moving. earshot stamps live packets with its own clock, and the mesh panel
  title warns when the daemon's clock disagrees by more than five minutes.
  Restarting meshtasticd fixes the daemon.
- The Meshtastic protobuf messages are a hand-written subset (`src/proto.rs`) with
  tags from `meshtastic/protobufs`. prost skips every field not declared there.

## License

MIT. See [LICENSE](LICENSE).
