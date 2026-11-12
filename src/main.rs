//! earshot: everything the radios on this machine can hear, on one terminal screen.
//!
//! ADS-B aircraft from readsb, LoRa mesh nodes and traffic from meshtasticd,
//! GNSS satellites from gpsd, plotted around home on one shared scope.

mod demo;
mod geo;
mod gpsd;
mod mesh;
mod proto;
mod readsb;
mod state;
mod sys;
mod ui;

use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;
use state::State;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use ui::{Panel, View};

const HELP: &str = "\
earshot: what this machine's radios can hear, on one terminal screen

usage: earshot [options]

sources (all on by default, each reconnects on its own):
  --readsb DIR        readsb JSON directory        [/run/readsb]
  --gpsd HOST:PORT    gpsd                         [127.0.0.1:2947]
  --mesh HOST:PORT    meshtasticd stream API       [127.0.0.1:4403]
  --no-adsb, --no-gnss, --no-mesh
  --demo              invented data, for working on the UI anywhere

display:
  --home LAT,LON      fix the scope centre (default: GPS fix, then readsb, then mesh)
  --range MILES       starting scope range: 5 10 25 50 100 250 400   [250]
  --km                kilometres instead of miles

checks:
  --snapshot WxH      render one frame to stdout as text and exit
  --wait SECS         let sources run this long before the snapshot  [4]
  --html FILE         with --snapshot, also write the frame as coloured HTML

keys: q quit · +/- range · tab focus · up/down scroll · 1-5 one panel · 0 all · u units
";

static TZ: OnceLock<i64> = OnceLock::new();

/// Local UTC offset in seconds, read once from `date +%z` (no tz crate needed).
pub fn tz_offset() -> i64 {
    *TZ.get_or_init(|| {
        let out = std::process::Command::new("date").arg("+%z").output().ok();
        let s = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        parse_tz(&s).unwrap_or(0)
    })
}

fn parse_tz(s: &str) -> Option<i64> {
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    if rest.len() != 4 {
        return None;
    }
    let h: i64 = rest[..2].parse().ok()?;
    let m: i64 = rest[2..].parse().ok()?;
    Some(sign * (h * 3600 + m * 60))
}

struct Args {
    readsb: Option<PathBuf>,
    gpsd: Option<String>,
    mesh: Option<String>,
    demo: bool,
    home: Option<(f64, f64)>,
    range: Option<f64>,
    km: bool,
    snapshot: Option<(u16, u16)>,
    wait: f64,
    html: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        readsb: Some("/run/readsb".into()),
        gpsd: Some("127.0.0.1:2947".into()),
        mesh: Some("127.0.0.1:4403".into()),
        demo: false,
        home: None,
        range: None,
        km: false,
        snapshot: None,
        wait: 4.0,
        html: None,
    };
    let mut it = std::env::args().skip(1);
    let need = |it: &mut dyn Iterator<Item = String>, flag: &str| it.next().ok_or(format!("{flag} needs a value"));
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("earshot {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--readsb" => a.readsb = Some(need(&mut it, &arg)?.into()),
            "--gpsd" => a.gpsd = Some(need(&mut it, &arg)?),
            "--mesh" => a.mesh = Some(need(&mut it, &arg)?),
            "--no-adsb" => a.readsb = None,
            "--no-gnss" => a.gpsd = None,
            "--no-mesh" => a.mesh = None,
            "--demo" => a.demo = true,
            "--km" => a.km = true,
            "--home" => {
                let v = need(&mut it, &arg)?;
                let (la, lo) = v.split_once(',').ok_or("--home wants LAT,LON")?;
                a.home = Some((la.trim().parse().map_err(|_| "bad latitude")?, lo.trim().parse().map_err(|_| "bad longitude")?));
            }
            "--range" => a.range = Some(need(&mut it, &arg)?.parse().map_err(|_| "--range wants miles")?),
            "--snapshot" => {
                let v = need(&mut it, &arg)?;
                let (w, h) = v.split_once('x').ok_or("--snapshot wants WxH, like 150x40")?;
                a.snapshot = Some((w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?));
            }
            "--wait" => a.wait = need(&mut it, &arg)?.parse().map_err(|_| "--wait wants seconds")?,
            "--html" => a.html = Some(need(&mut it, &arg)?.into()),
            other => return Err(format!("unknown option {other} (see --help)")),
        }
    }
    Ok(a)
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let o = std::process::Command::new("hostname").arg("-s").output().ok()?;
            Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
        })
        .unwrap_or_else(|| "localhost".into())
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("earshot: {e}");
            std::process::exit(2);
        }
    };
    tz_offset();
    let home = if args.demo { args.home.or(Some(demo::HOME)) } else { args.home };
    let st = State::new_shared(hostname(), args.demo, home);
    if args.demo {
        demo::spawn(st.clone());
    } else {
        if let Some(d) = args.readsb.clone() {
            readsb::spawn(st.clone(), d);
        } else {
            st.lock().unwrap().adsb.link = state::Link::Down("off (--no-adsb)".into());
        }
        if let Some(g) = args.gpsd.clone() {
            gpsd::spawn(st.clone(), g);
        } else {
            st.lock().unwrap().gnss.link = state::Link::Down("off (--no-gnss)".into());
        }
        if let Some(m) = args.mesh.clone() {
            mesh::spawn(st.clone(), m);
        } else {
            st.lock().unwrap().mesh.link = state::Link::Down("off (--no-mesh)".into());
        }
        sys::spawn(st.clone());
    }

    let mut view = View { km: args.km, ..Default::default() };
    if let Some(r) = args.range {
        view.range_i = ui::RANGES.iter().position(|&x| x >= r).unwrap_or(ui::RANGES.len() - 1);
    }

    if let Some((w, h)) = args.snapshot {
        std::thread::sleep(Duration::from_secs_f64(args.wait));
        let mut term = Terminal::new(TestBackend::new(w, h)).expect("test backend");
        {
            let g = st.lock().unwrap();
            term.draw(|f| ui::draw(f, &g, &view)).expect("draw");
        }
        let buf = term.backend().buffer().clone();
        print!("{}", buffer_text(&buf));
        if let Some(p) = &args.html {
            if let Err(e) = std::fs::write(p, buffer_html(&buf)) {
                eprintln!("earshot: writing {}: {e}", p.display());
                std::process::exit(1);
            }
        }
        return;
    }

    let mut term = ratatui::init();
    let res = run(&mut term, &st, &mut view);
    ratatui::restore();
    if let Err(e) = res {
        eprintln!("earshot: {e}");
        std::process::exit(1);
    }
}

fn run(term: &mut ratatui::DefaultTerminal, st: &state::Shared, v: &mut View) -> std::io::Result<()> {
    const CYCLE: [Panel; 5] = [Panel::Scope, Panel::Aircraft, Panel::Mesh, Panel::Traffic, Panel::Gnss];
    loop {
        {
            let g = st.lock().unwrap();
            term.draw(|f| ui::draw(f, &g, v))?;
        }
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        let Event::Key(k) = event::read()? else { continue };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        match k.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => return Ok(()),
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => return Ok(()),
            KeyCode::Esc | KeyCode::Char('0') => v.zoom = None,
            KeyCode::Char('+') | KeyCode::Char('=') => v.range_i = (v.range_i + 1).min(ui::RANGES.len() - 1),
            KeyCode::Char('-') | KeyCode::Char('_') => v.range_i = v.range_i.saturating_sub(1),
            KeyCode::Char('u') => v.km = !v.km,
            KeyCode::Tab | KeyCode::BackTab => {
                let i = CYCLE.iter().position(|&p| p == v.focus).unwrap_or(0);
                let n = if k.code == KeyCode::BackTab { i + CYCLE.len() - 1 } else { i + 1 };
                v.focus = CYCLE[n % CYCLE.len()];
                if v.zoom.is_some() {
                    v.zoom = Some(v.focus);
                }
            }
            KeyCode::Char(c @ '1'..='5') => {
                let p = CYCLE[(c as u8 - b'1') as usize];
                v.focus = p;
                v.zoom = if v.zoom == Some(p) { None } else { Some(p) };
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(s) = v.scroll_mut() {
                    *s += 1;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(s) = v.scroll_mut() {
                    *s = s.saturating_sub(1);
                }
            }
            KeyCode::PageDown => {
                if let Some(s) = v.scroll_mut() {
                    *s += 10;
                }
            }
            KeyCode::PageUp => {
                if let Some(s) = v.scroll_mut() {
                    *s = s.saturating_sub(10);
                }
            }
            KeyCode::Home => {
                if let Some(s) = v.scroll_mut() {
                    *s = 0;
                }
            }
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ snapshot output

fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
    let a = buf.area;
    let mut out = String::new();
    for y in 0..a.height {
        let mut line = String::new();
        let mut skip = 0;
        for x in 0..a.width {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let sym = buf[(x, y)].symbol();
            skip = unicode_width(sym).saturating_sub(1);
            line.push_str(sym);
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

fn unicode_width(s: &str) -> usize {
    // Every glyph earshot draws is single width; wide text comes only from node
    // names, where ratatui already blanks the trailing cell.
    if s.is_empty() { 0 } else { 1 }
}

fn css(c: Color, default: &str) -> String {
    match c {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Reset => default.to_string(),
        Color::White => "#ffffff".into(),
        Color::Black => "#000000".into(),
        Color::Gray => "#c0c0c0".into(),
        Color::DarkGray => "#808080".into(),
        _ => default.to_string(),
    }
}

/// The frame as an HTML page: one span per run of same-styled cells.
fn buffer_html(buf: &ratatui::buffer::Buffer) -> String {
    let a = buf.area;
    let mut body = String::new();
    for y in 0..a.height {
        let mut run_style = String::new();
        let mut run = String::new();
        let flush = |body: &mut String, style: &str, text: &mut String| {
            if !text.is_empty() {
                body.push_str(&format!("<span style=\"{style}\">{}</span>", text));
                text.clear();
            }
        };
        for x in 0..a.width {
            let c = &buf[(x, y)];
            let mut style = format!("color:{};", css(c.fg, "#d6dae0"));
            if c.bg != Color::Reset {
                style.push_str(&format!("background:{};", css(c.bg, "transparent")));
            }
            if c.modifier.contains(Modifier::BOLD) {
                style.push_str("font-weight:bold;");
            }
            if style != run_style {
                flush(&mut body, &run_style, &mut run);
                run_style = style;
            }
            let sym = c.symbol();
            let esc = match sym {
                "<" => "&lt;".to_string(),
                ">" => "&gt;".to_string(),
                "&" => "&amp;".to_string(),
                "" => String::new(),
                s => s.to_string(),
            };
            run.push_str(&esc);
        }
        flush(&mut body, &run_style, &mut run);
        body.push('\n');
    }
    format!(
        "<!doctype html><meta charset=utf-8><title>earshot snapshot</title>\
<style>body{{margin:0;background:#0b0d10}}pre{{margin:16px;font:14px/1.2 'JetBrains Mono','DejaVu Sans Mono',Menlo,monospace;color:#d6dae0}}</style>\
<pre>{body}</pre>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tz() {
        assert_eq!(parse_tz("-0600"), Some(-21600));
        assert_eq!(parse_tz("+0530"), Some(19800));
        assert_eq!(parse_tz("CST"), None);
    }
}
