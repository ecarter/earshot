//! Drawing. One colour rule runs through every panel:
//!
//!   hue        = which radio heard it, ordered by frequency, warm to cool:
//!                LoRa 906 MHz amber, ADS-B 1090 MHz green, GNSS 1575 MHz blue
//!   brightness = how recently it was heard (fresh is full, old fades to a floor)
//!
//! Chrome (borders, labels, rings) stays neutral grey so only heard things carry colour.

use crate::geo::{self, MI_TO_KM};
use crate::gpsd::constellation;
use crate::mesh::batt;
use crate::state::{now, Aircraft, Link, Node, State};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Circle, Points};
use ratatui::widgets::{Block, BorderType, Cell, Paragraph, Row, Table};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

type Rgb = (u8, u8, u8);
pub const LORA: Rgb = (255, 170, 70);
pub const ADSB: Rgb = (120, 225, 150);
pub const GNSS: Rgb = (115, 170, 255);
const TEXT: Rgb = (214, 218, 224);
const DIM: Rgb = (118, 124, 134);
const CHROME: Rgb = (64, 70, 80);
const FOCUS: Rgb = (150, 156, 168);
const WARN: Rgb = (236, 112, 92);

/// Seconds for brightness to fall most of the way, per radio. Planes report
/// every second, mesh nodes every few minutes to hours.
const ADSB_LIFE: f64 = 20.0;
const MESH_LIFE: f64 = 3600.0;
const FLOOR: f64 = 0.32;

fn rgb(c: Rgb) -> Color {
    Color::Rgb(c.0, c.1, c.2)
}

/// Brightness for something heard `age` seconds ago.
pub fn fresh(age: f64, life: f64) -> f64 {
    FLOOR + (1.0 - FLOOR) * (-(age.max(0.0)) / life).exp()
}

fn fade(c: Rgb, b: f64) -> Color {
    let s = |v: u8| (v as f64 * b).round().clamp(0.0, 255.0) as u8;
    Color::Rgb(s(c.0), s(c.1), s(c.2))
}

fn fg(c: Rgb) -> Style {
    Style::new().fg(rgb(c))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Panel {
    Scope,
    Aircraft,
    Mesh,
    Traffic,
    Gnss,
}

pub const RANGES: [f64; 7] = [5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 400.0];

pub struct View {
    pub range_i: usize,
    pub km: bool,
    pub focus: Panel,
    pub zoom: Option<Panel>,
    pub scroll_aircraft: usize,
    pub scroll_mesh: usize,
    pub scroll_traffic: usize,
}

impl Default for View {
    fn default() -> Self {
        View {
            range_i: 5,
            km: false,
            focus: Panel::Scope,
            zoom: None,
            scroll_aircraft: 0,
            scroll_mesh: 0,
            scroll_traffic: 0,
        }
    }
}

impl View {
    pub fn range_mi(&self) -> f64 {
        RANGES[self.range_i]
    }
    fn dist(&self, mi: f64) -> String {
        let v = if self.km { mi * MI_TO_KM } else { mi };
        if v < 10.0 { format!("{v:.1}") } else { format!("{v:.0}") }
    }
    fn unit(&self) -> &'static str {
        if self.km { "km" } else { "mi" }
    }
    pub fn scroll_mut(&mut self) -> Option<&mut usize> {
        match self.zoom.unwrap_or(self.focus) {
            Panel::Aircraft => Some(&mut self.scroll_aircraft),
            Panel::Mesh => Some(&mut self.scroll_mesh),
            Panel::Traffic => Some(&mut self.scroll_traffic),
            _ => None,
        }
    }
}

pub fn age(s: f64) -> String {
    let s = s.max(0.0);
    if s < 60.0 {
        format!("{}s", s as u64)
    } else if s < 3600.0 {
        format!("{}m", (s / 60.0) as u64)
    } else if s < 86400.0 {
        format!("{}h", (s / 3600.0) as u64)
    } else {
        format!("{}d", (s / 86400.0) as u64)
    }
}

fn clock(epoch: f64) -> String {
    // Local time without a tz crate: localtime_r through libc is not in std, so
    // use the offset the TZ-aware `date` would give, read once at startup.
    let t = epoch as i64 + crate::tz_offset();
    let d = t.rem_euclid(86400);
    format!("{:02}:{:02}:{:02}", d / 3600, d / 60 % 60, d % 60)
}

fn link_span(l: &Link) -> Option<Span<'static>> {
    match l {
        Link::Up => None,
        Link::Connecting => Some(Span::styled(" connecting… ", fg(DIM))),
        Link::Down(e) => Some(Span::styled(format!(" {e} "), fg(WARN))),
    }
}

fn block(title: Vec<Span<'static>>, focused: bool) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(fg(if focused { FOCUS } else { CHROME }))
        .title(Line::from(title))
}

fn band_title(band: Rgb, freq: &str, name: &str) -> Vec<Span<'static>> {
    vec![
        Span::raw(" "),
        Span::styled(freq.to_string(), Style::new().fg(rgb(band)).add_modifier(Modifier::BOLD)),
        Span::styled(format!(" {name} "), fg(TEXT)),
    ]
}

// ------------------------------------------------------------------ derived rows

struct AcRow<'a> {
    a: &'a Aircraft,
    dist: Option<f64>,
    brg: Option<f64>,
}

fn aircraft_rows<'a>(st: &'a State) -> Vec<AcRow<'a>> {
    let home = st.home();
    let mut rows: Vec<AcRow> = st
        .adsb
        .aircraft
        .iter()
        .map(|a| {
            let (dist, brg) = match (home, a.lat, a.lon) {
                (Some(h), Some(la), Some(lo)) => (
                    Some(geo::distance_mi(h.lat, h.lon, la, lo)),
                    Some(geo::bearing_deg(h.lat, h.lon, la, lo)),
                ),
                _ => (None, None),
            };
            AcRow { a, dist, brg }
        })
        .collect();
    rows.sort_by(|x, y| {
        x.dist
            .unwrap_or(f64::INFINITY)
            .total_cmp(&y.dist.unwrap_or(f64::INFINITY))
            .then(y.a.last.total_cmp(&x.a.last))
    });
    rows
}

fn node_rows(st: &State) -> Vec<&Node> {
    let mut v: Vec<&Node> = st.mesh.nodes.values().filter(|n| Some(n.num) != st.mesh.my_num).collect();
    v.sort_by(|a, b| b.last_heard.total_cmp(&a.last_heard).then(a.num.cmp(&b.num)));
    v
}

// ------------------------------------------------------------------ layout

pub fn draw(f: &mut Frame, st: &State, v: &View) {
    let area = f.area();
    let [head, body, foot] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1), Constraint::Length(1)]).areas(area);
    header(f, head, st);
    let narrow = area.width < 100 || area.height < 24;
    let zoom = v.zoom.or(narrow.then_some(v.focus));
    footer(f, foot, v, zoom.is_some());
    if let Some(p) = zoom {
        panel(f, body, p, st, v, true);
        return;
    }
    let [left, right] = Layout::horizontal([Constraint::Percentage(46), Constraint::Fill(1)]).areas(body);
    let gnss_h = if left.height >= 30 { 11 } else { 9 };
    let [scope, gnss] = Layout::vertical([Constraint::Fill(1), Constraint::Length(gnss_h)]).areas(left);
    let [ac, mesh, traffic] = Layout::vertical([
        Constraint::Percentage(33),
        Constraint::Percentage(40),
        Constraint::Fill(1),
    ])
    .areas(right);
    panel(f, scope, Panel::Scope, st, v, v.focus == Panel::Scope);
    panel(f, gnss, Panel::Gnss, st, v, v.focus == Panel::Gnss);
    panel(f, ac, Panel::Aircraft, st, v, v.focus == Panel::Aircraft);
    panel(f, mesh, Panel::Mesh, st, v, v.focus == Panel::Mesh);
    panel(f, traffic, Panel::Traffic, st, v, v.focus == Panel::Traffic);
}

fn panel(f: &mut Frame, r: Rect, p: Panel, st: &State, v: &View, focused: bool) {
    match p {
        Panel::Scope => scope(f, r, st, v, focused),
        Panel::Aircraft => aircraft(f, r, st, v, focused),
        Panel::Mesh => mesh(f, r, st, v, focused),
        Panel::Traffic => traffic(f, r, st, v, focused),
        Panel::Gnss => gnss(f, r, st, focused),
    }
}

fn header(f: &mut Frame, r: Rect, st: &State) {
    let t = now();
    let sep = || Span::styled("  ·  ", fg(CHROME));
    let me = st.mesh.my_num.and_then(|n| st.mesh.nodes.get(&n)).map(Node::name);
    let mut s = vec![
        Span::styled(" earshot ", Style::new().fg(rgb(TEXT)).add_modifier(Modifier::BOLD)),
        Span::styled(me.unwrap_or_else(|| st.host.clone()), fg(DIM)),
    ];
    if st.demo {
        s.push(Span::styled("  DEMO DATA ", Style::new().fg(rgb(WARN)).add_modifier(Modifier::BOLD)));
    }
    // Optional items with a priority: on a narrow screen the lowest go first.
    let mut items: Vec<(u8, Span<'static>)> = Vec::new();
    match st.home() {
        Some(h) => items.push((0, Span::styled(format!("home {:.3}, {:.3} ({})", h.lat, h.lon, h.source.label()), fg(DIM)))),
        None => items.push((4, Span::styled("home unknown", fg(WARN)))),
    }
    let sys = &st.sys;
    if let Some(b) = sys.battery {
        let state = if sys.charging { " charging" } else if sys.on_ac { " on ac" } else { "" };
        items.push((3, Span::styled(format!("batt {b}%{state}"), fg(if b <= 15 && !sys.charging { WARN } else { TEXT }))));
    }
    if let Some(c) = sys.temp_c {
        items.push((2, Span::styled(format!("{c:.0}°C"), fg(if c >= 75.0 { WARN } else { TEXT }))));
    }
    if let Some((ifc, dbm)) = &sys.wifi {
        items.push((1, Span::styled(format!("{ifc} {dbm} dBm"), fg(TEXT))));
    }
    let right = Line::from(Span::styled(format!("{} ", clock(t)), Style::new().fg(rgb(TEXT)).add_modifier(Modifier::BOLD)));
    let budget = (r.width as usize).saturating_sub(right.width() + 2);
    let fixed: usize = s.iter().map(Span::width).sum();
    loop {
        let used = fixed + items.iter().map(|(_, sp)| sp.width() + 5).sum::<usize>();
        if used <= budget || items.is_empty() {
            break;
        }
        let lowest = items.iter().enumerate().min_by_key(|(_, (p, _))| *p).map(|(i, _)| i).unwrap();
        items.remove(lowest);
    }
    for (_, sp) in items {
        s.push(sep());
        s.push(sp);
    }
    let left = Line::from(s);
    f.render_widget(Paragraph::new(left), r);
    f.render_widget(Paragraph::new(right).alignment(Alignment::Right), r);
}

fn footer(f: &mut Frame, r: Rect, v: &View, zoomed: bool) {
    let k = |key: &str, what: String| {
        vec![Span::styled(format!(" {key} "), Style::new().fg(rgb(TEXT)).add_modifier(Modifier::BOLD)), Span::styled(what, fg(DIM))]
    };
    let rng = format!("range {} {}  ", v.dist(v.range_mi()), v.unit());
    let mut s = Vec::new();
    s.extend(k("q", "quit  ".into()));
    s.extend(k("+/-", rng));
    s.extend(k("tab", "focus  ".into()));
    s.extend(k("↑↓", "scroll  ".into()));
    s.extend(k("1-5", "panel  ".into()));
    if zoomed {
        s.extend(k("0", "all panels  ".into()));
    }
    s.extend(k("u", "units".into()));
    f.render_widget(Paragraph::new(Line::from(s)), r);
}

// ------------------------------------------------------------------ scope

/// Ring distances in miles, roughly x5 apart; the range itself is always the outer ring.
const RINGS_MI: [f64; 4] = [1.0, 5.0, 25.0, 100.0];

/// Text placed on a canvas, snapped to whole cells so labels can be checked
/// for collisions before they are drawn. Mirrors how ratatui's Canvas maps a
/// label's (x, y) to a cell: scale by (size - 1) and truncate.
struct Grid {
    w: i32,
    h: i32,
    ax: f64,
    ay: f64,
    taken: Vec<bool>,
    out: Vec<(f64, f64, String, Style)>,
}

impl Grid {
    fn new(area: Rect, ax: f64, ay: f64) -> Grid {
        let (w, h) = (area.width.max(2) as i32, area.height.max(2) as i32);
        Grid { w, h, ax, ay, taken: vec![false; (w * h) as usize], out: Vec::new() }
    }
    fn cell(&self, x: f64, y: f64) -> (i32, i32) {
        let c = ((x + self.ax) * (self.w - 1) as f64 / (2.0 * self.ax)) as i32;
        let r = ((self.ay - y) * (self.h - 1) as f64 / (2.0 * self.ay)) as i32;
        (c, r)
    }
    fn free(&self, c: i32, r: i32, len: i32) -> bool {
        r >= 0 && r < self.h && c >= 0 && c + len <= self.w && (c..c + len).all(|i| !self.taken[(r * self.w + i) as usize])
    }
    /// Place `text` with its first cell at (c, r) if every cell is free.
    fn put(&mut self, c: i32, r: i32, text: &str, style: Style) -> bool {
        let len = text.width() as i32;
        if !self.free(c, r, len) {
            return false;
        }
        for i in c..c + len {
            self.taken[(r * self.w + i) as usize] = true;
        }
        // Centre of the cell, clamped inside the bounds so the canvas keeps it.
        let x = (-self.ax + (c as f64 + 0.5) * 2.0 * self.ax / (self.w - 1) as f64).min(self.ax);
        let y = (self.ay - (r as f64 + 0.5) * 2.0 * self.ay / (self.h - 1) as f64).max(-self.ay);
        self.out.push((x, y, text.to_string(), style));
        true
    }
    /// Like `put`, but also needs a free (or edge) cell before and/or after,
    /// so the text never touches its neighbours.
    fn put_gap(&mut self, c: i32, r: i32, text: &str, before: bool, after: bool, style: Style) -> bool {
        let len = text.width() as i32;
        let lo = if before { (c - 1).max(0) } else { c };
        let hi = if after { (c + len + 1).min(self.w) } else { c + len };
        r >= 0
            && r < self.h
            && lo >= 0
            && hi <= self.w
            && (lo..hi).all(|i| !self.taken[(r * self.w + i) as usize])
            && self.put(c, r, text, style)
    }
    fn put_spaced(&mut self, c: i32, r: i32, text: &str, style: Style) -> bool {
        self.put_gap(c, r, text, true, true, style)
    }
    /// A name beside the glyph at (c, r): right of it if there is room, else left.
    fn label(&mut self, c: i32, r: i32, text: &str, style: Style) -> bool {
        let len = text.width() as i32;
        self.put_gap(c + 1, r, text, false, true, style) || self.put_gap(c - len, r, text, true, false, style)
    }
    /// A glyph with an optional label beside it, right if there is room, else left.
    fn mark(&mut self, x: f64, y: f64, glyph: &str, label: Option<&str>, style: Style) -> bool {
        let (c, r) = self.cell(x, y);
        if !self.put(c, r, glyph, style) {
            return false;
        }
        if let Some(l) = label {
            self.label(c, r, l, style);
        }
        true
    }
}

fn scope(f: &mut Frame, r: Rect, st: &State, v: &View, focused: bool) {
    let t = now();
    let max = v.range_mi();
    let mut title = vec![Span::styled(" scope ", Style::new().fg(rgb(TEXT)).add_modifier(Modifier::BOLD))];
    title.push(Span::styled(format!("{} {} · log scale ", v.dist(max), v.unit()), fg(DIM)));
    let b = block(title, focused);
    let inner = b.inner(r);
    let Some(home) = st.home() else {
        f.render_widget(
            Paragraph::new("no home position: no GPS fix, no readsb receiver.json, no mesh position.\nset one with --home LAT,LON")
                .style(fg(DIM))
                .alignment(Alignment::Center)
                .block(b),
            r,
        );
        return;
    };
    let h = (home.lat, home.lon);
    // Cells are about twice as tall as wide; braille dots come out square, so
    // widen the x bounds by the panel's aspect and circles stay round.
    let ax = (inner.width as f64 / (inner.height.max(1) as f64 * 2.0)).max(0.5) * 1.06;
    let ay = 1.06;

    let mut rings: Vec<(f64, f64)> =
        RINGS_MI.iter().filter(|&&d| d < max * 0.8).map(|&d| (d, geo::scope_radius(d, max))).collect();
    rings.push((max, 1.0));

    let mut trails: Vec<(Color, Vec<(f64, f64)>)> = Vec::new();
    for (hex, tr) in &st.adsb.trails {
        let last = st.adsb.aircraft.iter().find(|a| &a.hex == hex).map(|a| a.last).unwrap_or(0.0);
        let bri = fresh(t - last, ADSB_LIFE);
        // Four bands along the trail, oldest dimmest: the path reads as motion.
        let n = tr.len().max(1);
        let mut bands: [Vec<(f64, f64)>; 4] = Default::default();
        for (i, &(la, lo, _)) in tr.iter().enumerate() {
            if let Some(p) = geo::scope_xy(h, (la, lo), max) {
                bands[(i * 4 / n).min(3)].push(p);
            }
        }
        for (i, pts) in bands.into_iter().enumerate() {
            if !pts.is_empty() {
                trails.push((fade(ADSB, bri * (0.25 + 0.15 * i as f64)), pts));
            }
        }
    }

    // Text goes on in priority order; anything that would overlap is dropped.
    let mut g = Grid::new(inner, ax, ay);
    let bold = |c: Color| Style::new().fg(c).add_modifier(Modifier::BOLD);
    g.mark(0.0, 0.0, "+", None, bold(rgb(TEXT)));
    let (_, top) = g.cell(0.0, 1.0);
    let (nc, _) = g.cell(0.0, 0.0);
    g.put(nc, top, "N", Style::new().fg(rgb(DIM)));

    let mut planes: Vec<(f64, f64, f64, &Aircraft)> = st
        .adsb
        .aircraft
        .iter()
        .filter_map(|a| {
            let p = (a.lat?, a.lon?);
            let (x, y) = geo::scope_xy(h, p, max)?;
            Some((geo::distance_mi(h.0, h.1, p.0, p.1), x, y, a))
        })
        .collect();
    planes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut nodes: Vec<(f64, f64, f64, &Node)> = st
        .mesh
        .nodes
        .values()
        .filter(|n| Some(n.num) != st.mesh.my_num)
        .filter_map(|n| {
            let (x, y) = geo::scope_xy(h, (n.lat?, n.lon?), max)?;
            let ago = if n.last_heard > 0.0 { t - n.last_heard } else { f64::INFINITY };
            Some((ago, x, y, n))
        })
        .collect();
    nodes.sort_by(|a, b| a.0.total_cmp(&b.0));

    // Placement order is priority: plane arrows, plane names, then mesh nodes
    // heard in the last 6 hours with their names, then older nodes as bare dots.
    let mut plane_labels: Vec<(f64, f64, String, Style)> = Vec::new();
    for &(_, x, y, a) in &planes {
        let st = bold(fade(ADSB, fresh(t - a.last, ADSB_LIFE)));
        if g.mark(x, y, a.track.map(geo::arrow).unwrap_or("◆"), None, st) {
            plane_labels.push((x, y, a.label(), st));
        }
    }
    for (x, y, l, st) in &plane_labels {
        let (c, r) = g.cell(*x, *y);
        g.label(c, r, l, *st);
    }
    const LABEL_AGE: f64 = 6.0 * 3600.0;
    for &(ago, x, y, n) in nodes.iter().filter(|n| n.0 < LABEL_AGE) {
        let short = n.short();
        g.mark(x, y, "•", Some(short.as_str()), Style::new().fg(fade(LORA, fresh(ago, MESH_LIFE))));
    }
    for &(ago, x, y, _) in nodes.iter().filter(|n| n.0 >= LABEL_AGE) {
        g.mark(x, y, "•", None, Style::new().fg(fade(LORA, fresh(ago, MESH_LIFE))));
    }
    // Ring distances read like a ruler along the east axis, where there is room.
    for &(d, rr) in &rings {
        let shown = if v.km { d * MI_TO_KM } else { d };
        let (c, row) = g.cell(rr, 0.0);
        let l = format!("{shown:.0}");
        let st = Style::new().fg(rgb(DIM));
        let _ = g.put_spaced(c + 1, row, &l, st) || g.put_spaced(c - l.width() as i32, row, &l, st);
    }

    let ring_color = rgb(CHROME);
    let texts = g.out;
    let canvas = Canvas::default()
        .block(b)
        .marker(Marker::Braille)
        .x_bounds([-ax, ax])
        .y_bounds([-ay, ay])
        .paint(move |ctx| {
            for &(_, rr) in &rings {
                ctx.draw(&Circle { x: 0.0, y: 0.0, radius: rr, color: ring_color });
            }
            for (c, pts) in &trails {
                ctx.draw(&Points { coords: pts, color: *c });
            }
            ctx.layer();
            for (x, y, s, st) in &texts {
                ctx.print(*x, *y, Line::styled(s.clone(), *st));
            }
        });
    f.render_widget(canvas, r);
}

// ------------------------------------------------------------------ tables

fn visible_rows(r: Rect) -> usize {
    r.height.saturating_sub(3) as usize // borders + header
}

fn empty(f: &mut Frame, r: Rect, b: Block<'static>, lines: Vec<Line<'static>>) {
    let inner = b.inner(r);
    f.render_widget(b, r);
    let pad = inner.height.saturating_sub(lines.len() as u16) / 2;
    let area = Rect { y: inner.y + pad, height: inner.height - pad, ..inner };
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

fn aircraft(f: &mut Frame, r: Rect, st: &State, v: &View, focused: bool) {
    let t = now();
    let a = &st.adsb;
    let rows = aircraft_rows(st);
    let mut title = band_title(ADSB, "1090 MHz", "ADS-B");
    title.push(Span::styled(format!("{} aircraft ", rows.len()), fg(DIM)));
    if let Some(rate) = a.msg_rate {
        title.push(Span::styled(format!("· {rate:.1} msg/s "), fg(DIM)));
    }
    title.extend(link_span(&a.link));
    let b = block(title, focused);
    if rows.is_empty() {
        let mut lines = vec![Line::styled("listening, no aircraft in earshot", fg(DIM))];
        let mut facts = Vec::new();
        if let Some(m) = a.messages_total {
            facts.push(format!("{} messages since readsb started", group(m)));
        }
        if let (Some(s), Some(n)) = (a.signal_db, a.noise_db) {
            facts.push(format!("signal {s:.1} / noise {n:.1} dBFS"));
        }
        if !facts.is_empty() {
            // One fact per line so a narrow panel never cuts one in half.
            lines.extend(facts.into_iter().map(|x| Line::styled(x, fg(DIM))));
        }
        empty(f, r, b, lines);
        return;
    }
    let vis = visible_rows(r);
    let start = v.scroll_aircraft.min(rows.len().saturating_sub(vis));
    let body: Vec<Row> = rows
        .iter()
        .skip(start)
        .take(vis)
        .map(|row| {
            let ac = row.a;
            let bri = fresh(t - ac.last, ADSB_LIFE);
            let txt = fade(TEXT, bri);
            let alt = if ac.on_ground { "gnd".into() } else { ac.alt_ft.map(|x| group(x.max(0) as u64)).unwrap_or_default() };
            let em = matches!(ac.squawk.as_deref(), Some("7500" | "7600" | "7700"));
            Row::new(vec![
                Cell::from(Span::styled(ac.label(), Style::new().fg(fade(ADSB, bri)).add_modifier(Modifier::BOLD))),
                Cell::from(alt),
                Cell::from(ac.gs_kt.map(|x| format!("{x:.0}")).unwrap_or_default()),
                Cell::from(row.dist.map(|d| v.dist(d)).unwrap_or_else(|| "·".into())),
                Cell::from(row.brg.map(|b| geo::compass(b).to_string()).unwrap_or_default()),
                Cell::from(Span::styled(
                    ac.squawk.clone().unwrap_or_default(),
                    if em { fg(WARN).add_modifier(Modifier::BOLD) } else { Style::new() },
                )),
                Cell::from(age(t - ac.last)),
            ])
            .style(Style::new().fg(txt))
        })
        .collect();
    let widths = [
        Constraint::Length(9),
        Constraint::Length(7),
        Constraint::Length(4),
        Constraint::Length(5),
        Constraint::Length(3),
        Constraint::Length(5),
        Constraint::Length(4),
    ];
    let unit = v.unit();
    let header = Row::new(vec!["flight", "alt ft", "kt", unit, "brg", "sqwk", "seen"]).style(fg(DIM));
    f.render_widget(Table::new(body, widths).header(header).column_spacing(1).block(b), r);
}

fn mesh(f: &mut Frame, r: Rect, st: &State, v: &View, focused: bool) {
    let t = now();
    let m = &st.mesh;
    let rows = node_rows(st);
    let heard_day = rows.iter().filter(|n| n.last_heard > 0.0 && t - n.last_heard < 86400.0).count();
    let mut title = band_title(LORA, "906 MHz", "LoRa mesh");
    title.push(Span::styled(format!("{} nodes · {heard_day} heard in 24h ", rows.len()), fg(DIM)));
    if m.link == Link::Connecting && !m.nodes.is_empty() {
        title.push(Span::styled(" loading node db… ", fg(DIM)));
    } else {
        title.extend(link_span(&m.link));
    }
    if let Some(s) = m.clock_skew {
        // Node-db "heard" times come from the daemon's clock too, so say so.
        let dir = if s > 0.0 { "behind" } else { "ahead" };
        title.push(Span::styled(format!(" daemon clock {} {dir} ", age(s.abs())), fg(WARN)));
    }
    let b = block(title, focused);
    if rows.is_empty() {
        let msg = match &m.link {
            Link::Down(e) => format!("no mesh: {e}"),
            _ => "waiting for the node database".into(),
        };
        empty(f, r, b, vec![Line::styled(msg, fg(DIM))]);
        return;
    }
    let home = st.home();
    let vis = visible_rows(r);
    let start = v.scroll_mesh.min(rows.len().saturating_sub(vis));
    let body: Vec<Row> = rows
        .iter()
        .skip(start)
        .take(vis)
        .map(|n| {
            let ago = if n.last_heard > 0.0 { t - n.last_heard } else { f64::INFINITY };
            let bri = fresh(ago, MESH_LIFE);
            let dist = match (home, n.lat, n.lon) {
                (Some(h), Some(la), Some(lo)) => v.dist(geo::distance_mi(h.lat, h.lon, la, lo)),
                _ => "·".into(),
            };
            Row::new(vec![
                Cell::from(Span::styled(n.short(), Style::new().fg(fade(LORA, bri)).add_modifier(Modifier::BOLD))),
                Cell::from(n.name()),
                Cell::from(n.hops.map(|h| h.to_string()).unwrap_or_else(|| "·".into())),
                Cell::from(n.snr.map(|s| format!("{s:.1}")).unwrap_or_else(|| "·".into())),
                Cell::from(dist),
                Cell::from(n.battery.map(batt).unwrap_or_else(|| "·".into())),
                Cell::from(if ago.is_finite() { age(ago) } else { "never".into() }),
            ])
            .style(Style::new().fg(fade(TEXT, bri)))
        })
        .collect();
    let widths = [
        Constraint::Length(5),
        Constraint::Fill(1),
        Constraint::Length(4),
        Constraint::Length(5),
        Constraint::Length(5),
        Constraint::Length(4),
        Constraint::Length(5),
    ];
    let header = Row::new(vec!["", "node", "hops", "snr", v.unit(), "batt", "heard"]).style(fg(DIM));
    f.render_widget(Table::new(body, widths).header(header).column_spacing(1).block(b), r);
}

fn traffic(f: &mut Frame, r: Rect, st: &State, v: &View, focused: bool) {
    let t = now();
    let m = &st.mesh;
    let mut title = vec![
        Span::raw(" "),
        Span::styled("906 MHz", Style::new().fg(rgb(LORA)).add_modifier(Modifier::BOLD)),
        Span::styled(" traffic ", fg(TEXT)),
        Span::styled(format!("{} packets since connect ", m.packets), fg(DIM)),
    ];
    if m.traffic.is_empty() {
        title.extend(link_span(&m.link));
    }
    let b = block(title, focused);
    if m.traffic.is_empty() {
        empty(f, r, b, vec![Line::styled("no packets heard since earshot connected", fg(DIM))]);
        return;
    }
    let vis = r.height.saturating_sub(2) as usize;
    let start = v.scroll_traffic.min(m.traffic.len().saturating_sub(vis));
    let lines: Vec<Line> = m
        .traffic
        .iter()
        .rev()
        .skip(start)
        .take(vis)
        .map(|p| {
            let bri = fresh(t - p.at, MESH_LIFE / 4.0);
            let kind_style = Style::new().fg(fade(LORA, bri));
            let kind_style = if p.kind == "text" { kind_style.add_modifier(Modifier::BOLD) } else { kind_style };
            Line::from(vec![
                Span::styled(format!("{} ", clock(p.at)), fg(DIM)),
                Span::styled(pad(&m.short_of(p.from), 6), Style::new().fg(fade(TEXT, bri))),
                Span::styled(format!("{:<9} ", p.kind), kind_style),
                Span::styled(p.text.clone(), Style::new().fg(fade(TEXT, if p.kind == "text" { bri } else { bri * 0.75 }))),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines).block(b), r);
}

// ------------------------------------------------------------------ gnss

fn gnss(f: &mut Frame, r: Rect, st: &State, focused: bool) {
    let g = &st.gnss;
    let used = g.sats.iter().filter(|s| s.used).count();
    let mut title = band_title(GNSS, "1575 MHz", "GNSS");
    title.push(Span::styled(format!("{} in view · {used} used ", g.sats.len()), fg(DIM)));
    title.extend(link_span(&g.link));
    let b = block(title, focused);
    let inner = b.inner(r);
    f.render_widget(b, r);
    let sky_w = (inner.height * 2 + 2).min(inner.width / 2);
    let [sky, stats] = Layout::horizontal([Constraint::Length(sky_w), Constraint::Fill(1)]).areas(inner);

    // Sky plot: centre is straight up, edge is the horizon, north at top.
    let ax = (sky.width as f64 / (sky.height.max(1) as f64 * 2.0)).max(0.5) * 1.12;
    let ay = 1.12;
    let pts: Vec<(f64, f64, bool, i32, Color)> = g
        .sats
        .iter()
        .filter_map(|s| {
            let (el, az) = (s.el?, s.az?);
            let rr = ((90.0 - el) / 90.0).clamp(0.0, 1.0);
            let a = az.to_radians();
            // Signal strength sets brightness here: a satellite is always "now".
            let bri = (s.ss.unwrap_or(20.0) / 45.0).clamp(0.35, 1.0);
            Some((rr * a.sin(), rr * a.cos(), s.used, s.prn, fade(GNSS, bri)))
        })
        .collect();
    let chrome = rgb(CHROME);
    let mut grid = Grid::new(sky, ax, ay);
    // Satellites in the fix claim space first and carry their number.
    let mut order: Vec<&(f64, f64, bool, i32, Color)> = pts.iter().collect();
    order.sort_by_key(|p| !p.2);
    for &&(x, y, used, prn, c) in &order {
        let n = prn.to_string();
        grid.mark(x, y, if used { "●" } else { "○" }, used.then_some(n.as_str()), Style::new().fg(c));
    }
    let texts = grid.out;
    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .x_bounds([-ax, ax])
        .y_bounds([-ay, ay])
        .paint(move |ctx| {
            ctx.draw(&Circle { x: 0.0, y: 0.0, radius: 1.0, color: chrome });
            ctx.draw(&Circle { x: 0.0, y: 0.0, radius: 2.0 / 3.0, color: chrome });
            ctx.draw(&Circle { x: 0.0, y: 0.0, radius: 1.0 / 3.0, color: chrome });
            ctx.layer();
            for (x, y, s, st) in &texts {
                ctx.print(*x, *y, Line::styled(s.clone(), *st));
            }
        });
    f.render_widget(canvas, sky);

    let row = |k: &str, val: Span<'static>| Line::from(vec![Span::styled(format!("{k:<9}"), fg(DIM)), val]);
    let fix = match g.mode {
        3 => Span::styled("3D fix", fg(GNSS).add_modifier(Modifier::BOLD)),
        2 => Span::styled("2D fix", fg(GNSS)),
        1 => Span::styled("no fix", fg(WARN)),
        _ => Span::styled("unknown", fg(DIM)),
    };
    let mut lines = vec![row("fix", fix)];
    match (g.lat, g.lon) {
        (Some(la), Some(lo)) if g.mode >= 2 => {
            let alt = g.alt_m.map(|a| format!(" · {a:.0} m")).unwrap_or_default();
            lines.push(row("position", Span::styled(format!("{la:.5}, {lo:.5}{alt}"), fg(TEXT))));
        }
        _ => lines.push(row("position", Span::styled("·", fg(DIM)))),
    }
    let by_sys = {
        let mut c: Vec<(&str, usize)> = Vec::new();
        for s in &g.sats {
            let n = constellation(s.gnss);
            match c.iter_mut().find(|(k, _)| *k == n) {
                Some(e) => e.1 += 1,
                None => c.push((n, 1)),
            }
        }
        c.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")
    };
    lines.push(row("sats", Span::styled(if by_sys.is_empty() { "none in view".into() } else { by_sys }, fg(TEXT))));
    let no_pos = g.sats.iter().filter(|s| s.el.is_none() || s.az.is_none()).count();
    if no_pos > 0 {
        lines.push(row("", Span::styled(format!("{no_pos} heard without el/az (no almanac yet)"), fg(DIM))));
    }
    lines.push(row("hdop", Span::styled(g.hdop.map(|h| format!("{h:.1}")).unwrap_or_else(|| "·".into()), fg(TEXT))));
    if let Some(d) = &g.device {
        lines.push(row("device", Span::styled(d.clone(), fg(DIM))));
    }
    if let Some(tp) = g.last_tpv {
        lines.push(row("updated", Span::styled(format!("{} ago", age(now() - tp)), fg(DIM))));
    }
    f.render_widget(Paragraph::new(lines), stats);
}

/// Left-align to a display width (emoji short names are two cells wide).
fn pad(s: &str, w: usize) -> String {
    let mut out = s.to_string();
    out.push_str(&" ".repeat(w.saturating_sub(s.width())));
    out
}

/// 2126274 -> "2,126,274"
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freshness_falls_and_floors() {
        assert!((fresh(0.0, 10.0) - 1.0).abs() < 1e-12);
        assert!(fresh(5.0, 10.0) < fresh(1.0, 10.0));
        assert!(fresh(1e9, 10.0) >= FLOOR - 1e-12);
        assert!(fresh(f64::INFINITY, 10.0) >= FLOOR - 1e-12);
    }

    #[test]
    fn ages() {
        assert_eq!(age(5.0), "5s");
        assert_eq!(age(125.0), "2m");
        assert_eq!(age(7300.0), "2h");
        assert_eq!(age(200000.0), "2d");
    }

    fn header_row(w: u16) -> String {
        use crate::state::{State, Sys};
        let st = State::new_shared("uconsole".into(), false, Some((38.972, -95.235)));
        st.lock().unwrap().sys = Sys {
            battery: Some(100),
            charging: true,
            on_ac: true,
            temp_c: Some(37.0),
            wifi: Some(("wlan0".into(), -46)),
        };
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 30)).unwrap();
        let g = st.lock().unwrap();
        term.draw(|f| draw(f, &g, &View::default())).unwrap();
        let buf = term.backend().buffer();
        (0..w).map(|x| buf[(x, 0)].symbol().to_string()).collect()
    }

    #[test]
    fn header_clock_never_overlaps() {
        for w in [60u16, 80, 106, 150, 200] {
            let row = header_row(w);
            let t: Vec<char> = row.trim_end().chars().collect();
            let clock: String = t[t.len() - 8..].iter().collect();
            assert!(clock.chars().nth(2) == Some(':') && clock.chars().nth(5) == Some(':'), "width {w}: {row:?}");
            assert_eq!(t[t.len() - 9], ' ', "width {w}: clock glued to the text before it: {row:?}");
        }
        assert!(header_row(200).contains("home 38.972"), "wide screens keep everything");
        assert!(!header_row(80).contains("home"), "narrow screens drop home first");
        assert!(header_row(80).contains("batt 100%"), "battery outlives home");
    }

    #[test]
    fn spaced_labels_keep_a_gap() {
        let mut g = Grid::new(Rect::new(0, 0, 20, 3), 1.0, 1.0);
        assert!(g.put(2, 1, "100", Style::new()));
        assert!(!g.put_spaced(5, 1, "250", Style::new()), "would touch 100");
        assert!(g.put_spaced(6, 1, "250", Style::new()));
        assert!(g.put_spaced(17, 1, "25", Style::new()), "the right edge counts as a gap");
    }

    #[test]
    fn labels_sit_beside_their_glyph_with_a_gap_outside() {
        let mut g = Grid::new(Rect::new(0, 0, 30, 3), 1.0, 1.0);
        assert!(g.put(10, 1, "→", Style::new()));
        assert!(g.label(10, 1, "SKW2281", Style::new()), "right of its own glyph");
        assert!(g.put(18, 1, "←", Style::new()), "the gap cell after the label stays free");
        assert!(!g.label(18, 1, "SWA451", Style::new().fg(Color::Red)) || g.out.last().unwrap().0 > 0.0);
        // Left side would touch SKW2281's end at cell 16; right side has room.
        let placed = g.out.iter().filter(|o| o.2 == "SWA451").count();
        assert_eq!(placed, 1);
        let (x, _, _, _) = g.out.iter().find(|o| o.2 == "SWA451").unwrap();
        let (c, _) = g.cell(*x, 0.0);
        assert_eq!(c, 19, "placed right of its glyph, not glued to SKW2281");
    }

    #[test]
    fn pad_counts_display_width() {
        assert_eq!(pad("ab", 4), "ab  ");
        assert_eq!(pad("🦅", 4), "🦅  ");
        assert_eq!(pad("toolong", 3), "toolong");
    }

    #[test]
    fn grouping() {
        assert_eq!(group(2126274), "2,126,274");
        assert_eq!(group(999), "999");
        assert_eq!(group(1000), "1,000");
    }
}
