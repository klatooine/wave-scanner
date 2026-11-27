//! TLE management, SGP4 propagation and pass prediction for the Meteor-M satellites.
use anyhow::{anyhow, Result};
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct SatInfo {
    pub name: &'static str,
    pub norad: u32,
    pub freqs_mhz: &'static [f64],
    /// Fallback TLE (used only when Celestrak is unreachable — accuracy degrades with age).
    pub tle: (&'static str, &'static str),
}

pub const SATS: &[SatInfo] = &[
    SatInfo {
        name: "METEOR-M2 3",
        norad: 57166,
        freqs_mhz: &[137.900, 137.100],
        tle: (
            "1 57166U 23091A   26142.31218763 -.00000009  00000-0  14826-4 0  9991",
            "2 57166  98.6096 197.8175 0002938 235.3286 124.7616 14.24044287150834",
        ),
    },
    SatInfo {
        name: "METEOR-M2 4",
        norad: 59051,
        freqs_mhz: &[137.900, 137.100],
        tle: (
            "1 59051U 24039A   26167.62069696  .00000001  00000-0  19950-4 0  9993",
            "2 59051  98.7010 126.9258 0007253 162.5453 197.5976 14.22429458119188",
        ),
    },
];

pub struct Sat {
    pub info: SatInfo,
    pub elements: sgp4::Elements,
    pub constants: sgp4::Constants,
    pub tle_source: String,
}

#[derive(Clone, Debug)]
pub struct Observer {
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f64,
}

#[derive(Clone, Debug)]
pub struct Pass {
    pub sat: String,
    pub norad: u32,
    pub aos: DateTime<Utc>,
    pub los: DateTime<Utc>,
    pub tca: DateTime<Utc>,
    pub max_el: f64,
    pub aos_az: f64,
    pub los_az: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub az: f64,
    pub el: f64,
    pub range_km: f64,
}

fn parse(name: &str, l1: &str, l2: &str) -> Result<(sgp4::Elements, sgp4::Constants)> {
    let el = sgp4::Elements::from_tle(Some(name.to_string()), l1.trim().as_bytes(), l2.trim().as_bytes())
        .map_err(|e| anyhow!("TLE parse: {e}"))?;
    let c = sgp4::Constants::from_elements(&el).map_err(|e| anyhow!("SGP4: {e}"))?;
    Ok((el, c))
}

/// Load TLE: fresh cache (<24h) → Celestrak → stale cache → built-in fallback.
pub fn load_sat(info: &SatInfo, cache_dir: &Path, allow_net: bool) -> Result<Sat> {
    let cache = cache_dir.join(format!("{}.tle", info.norad));
    let fresh = std::fs::metadata(&cache)
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map(|e| e.as_secs() < 86_400).unwrap_or(false))
        .unwrap_or(false);
    let from_text = |txt: &str| -> Option<(String, String)> {
        let lines: Vec<&str> = txt.lines().map(|l| l.trim_end()).filter(|l| !l.is_empty()).collect();
        let i = lines.iter().position(|l| l.starts_with("1 "))?;
        Some((lines[i].to_string(), lines.get(i + 1)?.to_string()))
    };
    if fresh {
        if let Some((a, b)) = std::fs::read_to_string(&cache).ok().as_deref().and_then(from_text) {
            let (e, c) = parse(info.name, &a, &b)?;
            return Ok(Sat { info: info.clone(), elements: e, constants: c, tle_source: "cache".into() });
        }
    }
    if allow_net {
        let url = format!("https://celestrak.org/NORAD/elements/gp.php?CATNR={}&FORMAT=TLE", info.norad);
        match ureq::get(&url).call().and_then(|mut r| r.body_mut().read_to_string()) {
            Ok(txt) => {
                if let Some((a, b)) = from_text(&txt) {
                    if let Ok((e, c)) = parse(info.name, &a, &b) {
                        let _ = std::fs::create_dir_all(cache_dir);
                        let _ = std::fs::write(&cache, format!("{}\n{}\n{}\n", info.name, a, b));
                        crate::okay!("orbit", "{}: fresh TLE from Celestrak", info.name);
                        return Ok(Sat { info: info.clone(), elements: e, constants: c, tle_source: "celestrak".into() });
                    }
                }
                crate::warn!("orbit", "{}: Celestrak returned no usable TLE", info.name);
            }
            Err(e) => crate::warn!("orbit", "{}: TLE download failed: {e}", info.name),
        }
    }
    if let Some((a, b)) = std::fs::read_to_string(&cache).ok().as_deref().and_then(from_text) {
        let (e, c) = parse(info.name, &a, &b)?;
        return Ok(Sat { info: info.clone(), elements: e, constants: c, tle_source: "stale cache".into() });
    }
    let (e, c) = parse(info.name, info.tle.0, info.tle.1)?;
    crate::warn!("orbit", "{}: using built-in fallback TLE (epoch {}) — predictions may be off by minutes", info.name, e.datetime);
    Ok(Sat { info: info.clone(), elements: e, constants: c, tle_source: "built-in".into() })
}

fn julian(t: &DateTime<Utc>) -> f64 {
    t.timestamp() as f64 / 86400.0 + 2440587.5 + t.timestamp_subsec_nanos() as f64 * 1e-9 / 86400.0
}

fn gmst(t: &DateTime<Utc>) -> f64 {
    let d = julian(t) - 2451545.0;
    let tt = d / 36525.0;
    let g = 280.46061837 + 360.98564736629 * d + 0.000387933 * tt * tt - tt * tt * tt / 38_710_000.0;
    g.rem_euclid(360.0).to_radians()
}

fn geodetic_to_ecef(lat: f64, lon: f64, alt_km: f64) -> [f64; 3] {
    let a = 6378.137;
    let f = 1.0 / 298.257223563;
    let e2 = f * (2.0 - f);
    let (sl, cl) = lat.to_radians().sin_cos();
    let (so, co) = lon.to_radians().sin_cos();
    let n = a / (1.0 - e2 * sl * sl).sqrt();
    [(n + alt_km) * cl * co, (n + alt_km) * cl * so, (n * (1.0 - e2) + alt_km) * sl]
}

impl Sat {
    pub fn ecef(&self, t: &DateTime<Utc>) -> Option<[f64; 3]> {
        let naive: NaiveDateTime = t.naive_utc();
        let mins = self.elements.datetime_to_minutes_since_epoch(&naive).ok()?;
        let p = self.constants.propagate(mins).ok()?;
        let g = gmst(t);
        let (s, c) = g.sin_cos();
        let [x, y, z] = p.position;
        Some([c * x + s * y, -s * x + c * y, z])
    }

    pub fn look(&self, obs: &Observer, t: &DateTime<Utc>) -> Option<Look> {
        let sat = self.ecef(t)?;
        let o = geodetic_to_ecef(obs.lat, obs.lon, obs.alt_m / 1000.0);
        let d = [sat[0] - o[0], sat[1] - o[1], sat[2] - o[2]];
        let (sl, cl) = obs.lat.to_radians().sin_cos();
        let (so, co) = obs.lon.to_radians().sin_cos();
        let e = -so * d[0] + co * d[1];
        let n = -sl * co * d[0] - sl * so * d[1] + cl * d[2];
        let u = cl * co * d[0] + cl * so * d[1] + sl * d[2];
        let range = (e * e + n * n + u * u).sqrt();
        Some(Look { az: e.atan2(n).to_degrees().rem_euclid(360.0), el: (u / range).asin().to_degrees(), range_km: range })
    }

    /// Doppler shift (Hz) for a downlink at `freq_hz`.
    pub fn doppler(&self, obs: &Observer, t: &DateTime<Utc>, freq_hz: f64) -> Option<f64> {
        let r0 = self.look(obs, t)?.range_km;
        let r1 = self.look(obs, &(*t + Duration::milliseconds(1000)))?.range_km;
        let rr = (r1 - r0) * 1000.0; // m/s
        Some(-rr / 299_792_458.0 * freq_hz)
    }

    pub fn passes(&self, obs: &Observer, from: DateTime<Utc>, hours: i64, min_el: f64) -> Vec<Pass> {
        let mut out = vec![];
        let end = from + Duration::hours(hours);
        let step = Duration::seconds(30);
        let el_at = |t: &DateTime<Utc>| self.look(obs, t).map(|l| l.el).unwrap_or(-90.0);
        let mut t = from;
        let mut prev = el_at(&t);
        let mut aos: Option<DateTime<Utc>> = if prev > 0.0 { Some(from) } else { None };
        while t < end {
            let nt = t + step;
            let e = el_at(&nt);
            if prev <= 0.0 && e > 0.0 {
                aos = Some(refine(&el_at, t, nt));
            } else if prev > 0.0 && e <= 0.0 {
                if let Some(a) = aos.take() {
                    let los = refine(&el_at, t, nt);
                    // max elevation
                    let mut best = (a, -90.0);
                    let mut s = a;
                    while s <= los {
                        let v = el_at(&s);
                        if v > best.1 { best = (s, v); }
                        s += Duration::seconds(10);
                    }
                    if best.1 >= min_el {
                        out.push(Pass {
                            sat: self.info.name.to_string(),
                            norad: self.info.norad,
                            aos: a,
                            los,
                            tca: best.0,
                            max_el: best.1,
                            aos_az: self.look(obs, &a).map(|l| l.az).unwrap_or(0.0),
                            los_az: self.look(obs, &los).map(|l| l.az).unwrap_or(0.0),
                        });
                    }
                }
            }
            prev = e;
            t = nt;
        }
        out
    }
}

fn refine(el: &dyn Fn(&DateTime<Utc>) -> f64, mut a: DateTime<Utc>, mut b: DateTime<Utc>) -> DateTime<Utc> {
    let rising = el(&a) <= 0.0;
    while (b - a).num_milliseconds() > 1000 {
        let m = a + (b - a) / 2;
        let up = el(&m) > 0.0;
        if up == rising { b = m } else { a = m }
    }
    b
}

pub fn compass(az: f64) -> &'static str {
    const D: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    D[(((az + 22.5).rem_euclid(360.0)) / 45.0) as usize % 8]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passes_exist() {
        let sat = load_sat(&SATS[0], Path::new("/tmp/ws-tle-test"), false).unwrap();
        let obs = Observer { lat: 40.4168, lon: -3.7038, alt_m: 650.0 };
        let t: DateTime<Utc> = sat.elements.datetime.and_utc();
        let p = sat.passes(&obs, t, 24, 0.0);
        // a sun-synchronous LEO gives ~4-8 passes/day at mid latitudes
        assert!(p.len() >= 3 && p.len() <= 10, "{}", p.len());
        for x in &p {
            assert!(x.los > x.aos && x.max_el > 0.0 && x.max_el <= 90.0);
            let dur = (x.los - x.aos).num_minutes();
            assert!(dur > 0 && dur < 20, "{dur}");
        }
        let d = sat.doppler(&obs, &p[0].aos, 137.9e6).unwrap();
        assert!(d > 1000.0 && d < 4000.0, "aos doppler {d}");
    }
}

/// Sun elevation (degrees) at a place and time (low-precision solar position, ±0.5°).
pub fn sun_elevation(lat: f64, lon: f64, t: &DateTime<Utc>) -> f64 {
    let n = julian(t) - 2451545.0;
    let l = (280.460 + 0.9856474 * n).rem_euclid(360.0);
    let g = (357.528 + 0.9856003 * n).rem_euclid(360.0).to_radians();
    let lambda = (l + 1.915 * g.sin() + 0.020 * (2.0 * g).sin()).to_radians();
    let eps = (23.439 - 0.0000004 * n).to_radians();
    let ra = (eps.cos() * lambda.sin()).atan2(lambda.cos());
    let dec = (eps.sin() * lambda.sin()).asin();
    let h = gmst(t) + lon.to_radians() - ra;
    let phi = lat.to_radians();
    (phi.sin() * dec.sin() + phi.cos() * dec.cos() * h.cos()).asin().to_degrees()
}

/// Expected image quality from the pass' maximum elevation.
pub fn pass_quality(max_el: f64) -> (&'static str, u8) {
    match max_el {
        e if e >= 50.0 => ("excellent", 4),
        e if e >= 30.0 => ("good", 3),
        e if e >= 18.0 => ("fair", 2),
        _ => ("poor (low)", 1),
    }
}

/// First upcoming pass worth capturing (max elevation ≥ 18°), plus whether it's in daylight.
pub fn next_image(passes: &[Pass], obs: &Observer, now: DateTime<Utc>) -> Option<(Pass, bool)> {
    passes
        .iter()
        .filter(|p| p.los > now && p.max_el >= 18.0)
        .map(|p| (p.clone(), sun_elevation(obs.lat, obs.lon, &p.tca) > 5.0))
        .next()
}

#[cfg(test)]
mod sun_tests {
    use super::*;
    use chrono::TimeZone;
    #[test]
    fn madrid_sun() {
        // Madrid, summer solstice, ~local solar noon (≈ 14:15 CEST = 12:15 UTC): ~73°
        let t = Utc.with_ymd_and_hms(2026, 6, 21, 12, 15, 0).unwrap();
        let e = sun_elevation(40.4168, -3.7038, &t);
        assert!((e - 73.0).abs() < 1.5, "{e}");
        // midnight → well below horizon
        let t = Utc.with_ymd_and_hms(2026, 11, 24, 23, 0, 0).unwrap();
        assert!(sun_elevation(40.4168, -3.7038, &t) < -40.0);
    }
}
