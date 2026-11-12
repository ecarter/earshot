//! Distances, bearings and the scope's log-radial projection.

const EARTH_MI: f64 = 3958.8;
pub const MI_TO_KM: f64 = 1.609_344;

/// Great-circle distance in statute miles.
pub fn distance_mi(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = (lat2 - lat1).to_radians();
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * EARTH_MI * a.sqrt().asin()
}

/// Initial bearing from point 1 to point 2, degrees clockwise from north.
pub fn bearing_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dl = (lon2 - lon1).to_radians();
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    (y.atan2(x).to_degrees() + 360.0) % 360.0
}

/// Distance at which the log scale bends: closer than this is roughly linear.
pub const SCOPE_KNEE_MI: f64 = 2.0;

/// Radius on the scope (0 at home, 1 at `max_mi`) for a distance. Log so that a
/// neighbour's node a mile away and an airliner 200 miles out share one picture.
pub fn scope_radius(d_mi: f64, max_mi: f64) -> f64 {
    (1.0 + d_mi / SCOPE_KNEE_MI).ln() / (1.0 + max_mi / SCOPE_KNEE_MI).ln()
}

/// Scope coordinates (x east, y north) for a point, or None if beyond range.
pub fn scope_xy(home: (f64, f64), p: (f64, f64), max_mi: f64) -> Option<(f64, f64)> {
    let d = distance_mi(home.0, home.1, p.0, p.1);
    if d > max_mi {
        return None;
    }
    let r = scope_radius(d, max_mi);
    let b = bearing_deg(home.0, home.1, p.0, p.1).to_radians();
    Some((r * b.sin(), r * b.cos()))
}

/// Eight-way arrow for a heading.
pub fn arrow(track: f64) -> &'static str {
    const A: [&str; 8] = ["↑", "↗", "→", "↘", "↓", "↙", "←", "↖"];
    A[(((track + 22.5).rem_euclid(360.0)) / 45.0) as usize % 8]
}

pub fn compass(b: f64) -> &'static str {
    const C: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    C[(((b + 22.5).rem_euclid(360.0)) / 45.0) as usize % 8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_distance() {
        // New York to Philadelphia, about 81 miles between city centres.
        let d = distance_mi(40.7128, -74.0060, 39.9526, -75.1652);
        assert!((d - 81.0).abs() < 3.0, "got {d}");
    }

    #[test]
    fn bearing_cardinals() {
        assert!((bearing_deg(0.0, 0.0, 1.0, 0.0) - 0.0).abs() < 1e-6);
        assert!((bearing_deg(0.0, 0.0, 0.0, 1.0) - 90.0).abs() < 1e-6);
        assert!((bearing_deg(0.0, 0.0, -1.0, 0.0) - 180.0).abs() < 1e-6);
        assert!((bearing_deg(0.0, 0.0, 0.0, -1.0) - 270.0).abs() < 1e-6);
    }

    #[test]
    fn scope_scale_is_monotonic_and_bounded() {
        assert_eq!(scope_radius(0.0, 250.0), 0.0);
        assert!((scope_radius(250.0, 250.0) - 1.0).abs() < 1e-12);
        let mut last = -1.0;
        for d in [0.5, 1.0, 5.0, 25.0, 100.0, 250.0] {
            let r = scope_radius(d, 250.0);
            assert!(r > last);
            last = r;
        }
        // A 1-mile neighbour is not crushed into the centre.
        assert!(scope_radius(1.0, 250.0) > 0.08);
    }

    #[test]
    fn out_of_range_is_dropped() {
        assert!(scope_xy((38.0, -95.0), (43.0, -95.0), 100.0).is_none());
        let (x, y) = scope_xy((38.0, -95.0), (38.5, -95.0), 100.0).unwrap();
        assert!(x.abs() < 1e-6 && y > 0.0);
    }

    #[test]
    fn arrows() {
        assert_eq!(arrow(0.0), "↑");
        assert_eq!(arrow(359.0), "↑");
        assert_eq!(arrow(90.0), "→");
        assert_eq!(arrow(200.0), "↓");
    }
}
