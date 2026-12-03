//! The remote screen sizes neko offers, and which of them suit the window. stream.js reports what
//! neko's socket said; only admins are sent the list, and only admins may change the size.

use serde::Deserialize;

/// Bounds for what a page may report: anything outside them is dropped.
const MAX_SIDE: u32 = 16_384;
const MAX_RATE: u16 = 1_000;
const MAX_SIZES: usize = 512;
/// When neko has not said its rate, fitting assumes this.
const DEFAULT_RATE: u16 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    pub rate: u16,
}

impl Size {
    fn valid(&self) -> bool {
        (1..=MAX_SIDE).contains(&self.width)
            && (1..=MAX_SIDE).contains(&self.height)
            && (1..=MAX_RATE).contains(&self.rate)
    }

    fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    fn same_size(&self, other: &Size) -> bool {
        (self.width, self.height) == (other.width, other.height)
    }

    pub fn label(&self) -> String {
        format!("{} × {}, {} fps", self.width, self.height, self.rate)
    }

    pub fn id(&self) -> String {
        format!("screen:{}x{}@{}", self.width, self.height, self.rate)
    }

    /// Another id for the same size, for a second item that picks it.
    pub fn alias(&self, name: &str) -> String {
        format!("{}#{name}", self.id())
    }

    pub fn from_id(id: &str) -> Option<Size> {
        let id = id.split('#').next()?;
        let (size, rate) = id.strip_prefix("screen:")?.split_once('@')?;
        let (width, height) = size.split_once('x')?;
        Some(Size {
            width: width.parse().ok()?,
            height: height.parse().ok()?,
            rate: rate.parse().ok()?,
        })
    }
}

/// The space the picture has in the page, in CSS pixels (macOS points). Also a window size.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Area {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Deserialize)]
pub struct Report {
    pub current: Option<Size>,
    /// None for anyone but an admin.
    pub sizes: Option<Vec<Size>>,
    pub area: Option<Area>,
    /// We have control of the remote desktop.
    #[serde(default)]
    pub host: bool,
    /// neko's sound is muted.
    #[serde(default)]
    pub muted: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Screen {
    pub current: Option<Size>,
    /// Largest first; empty when neko did not send a list.
    pub sizes: Vec<Size>,
    /// The largest size that fits the window, one remote pixel per point: no larger than what
    /// the window shows, so nothing is encoded, sent and decoded only to be scaled away.
    pub fit: Option<Size>,
    /// The most pixels, then the highest rate.
    pub best: Option<Size>,
}

impl Screen {
    pub fn offers(&self, size: &Size) -> bool {
        self.sizes.contains(size)
    }
}

pub fn choose(report: Report) -> Screen {
    let current = report.current.filter(Size::valid);
    let mut sizes: Vec<Size> = report
        .sizes
        .unwrap_or_default()
        .into_iter()
        .take(MAX_SIZES)
        .filter(Size::valid)
        .collect();
    sizes.sort_by(|a, b| {
        (b.pixels(), b.width, b.rate).cmp(&(a.pixels(), a.width, a.rate))
    });
    sizes.dedup();

    let best = sizes.first().copied();
    let area = report
        .area
        .filter(|a| a.width.is_finite() && a.height.is_finite() && a.width > 0.0 && a.height > 0.0);
    let fit = area.and_then(|area| fit(&sizes, area, current));
    Screen {
        current,
        sizes,
        fit,
        best,
    }
}

/// `sizes` is sorted largest first.
fn fit(sizes: &[Size], area: Area, current: Option<Size>) -> Option<Size> {
    // a fraction of a point is rounding, not a smaller window
    let fits = |s: &&Size| {
        f64::from(s.width) <= area.width + 1.0 && f64::from(s.height) <= area.height + 1.0
    };
    // nothing fits: the smallest there is
    let size = sizes.iter().find(fits).or_else(|| sizes.last())?;
    let rates: Vec<u16> = sizes
        .iter()
        .filter(|s| s.same_size(size))
        .map(|s| s.rate)
        .collect();
    // the rate in use, or the nearest one below it, or failing that the lowest
    let want = current.map_or(DEFAULT_RATE, |c| c.rate);
    let rate = rates
        .iter()
        .copied()
        .filter(|&r| r <= want)
        .max()
        .or_else(|| rates.iter().copied().min())?;
    Some(Size { rate, ..*size })
}

/// The window size, in points, at which `screen` shows one remote pixel per point: the picture
/// area grows to the screen and neko's own panels (`inner` minus `area`) stay as they are. Scaled
/// down with its shape kept when that would not fit in `limit`.
pub fn window_for(screen: Size, inner: Area, area: Area, limit: Area) -> Area {
    let panels_w = (inner.width - area.width).max(0.0);
    let panels_h = (inner.height - area.height).max(0.0);
    let (w, h) = (f64::from(screen.width), f64::from(screen.height));
    let scale = ((limit.width - panels_w) / w)
        .min((limit.height - panels_h) / h)
        .min(1.0)
        .max(0.1);
    Area {
        width: (w * scale + panels_w).round(),
        height: (h * scale + panels_h).round(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(width: u32, height: u32, rate: u16) -> Size {
        Size {
            width,
            height,
            rate,
        }
    }

    fn report(current: Option<Size>, sizes: &[Size], area: (f64, f64)) -> Report {
        Report {
            host: false,
            muted: false,
            current,
            sizes: Some(sizes.to_vec()),
            area: Some(Area {
                width: area.0,
                height: area.1,
            }),
        }
    }

    const LIST: [Size; 7] = [
        Size { width: 1280, height: 720, rate: 30 },
        Size { width: 1280, height: 720, rate: 60 },
        Size { width: 1920, height: 1080, rate: 30 },
        Size { width: 1920, height: 1080, rate: 60 },
        Size { width: 3840, height: 2160, rate: 30 },
        Size { width: 1024, height: 768, rate: 60 },
        Size { width: 1280, height: 720, rate: 30 },
    ];

    #[test]
    fn sorts_largest_first_without_repeats() {
        let screen = choose(report(None, &LIST, (1500.0, 900.0)));
        assert_eq!(screen.sizes.len(), 6);
        assert_eq!(screen.sizes[0], s(3840, 2160, 30));
        assert_eq!(screen.sizes[1], s(1920, 1080, 60));
        assert_eq!(screen.sizes[2], s(1920, 1080, 30));
        assert_eq!(screen.sizes[5], s(1024, 768, 60));
    }

    #[test]
    fn best_is_most_pixels() {
        let screen = choose(report(None, &LIST, (1500.0, 900.0)));
        assert_eq!(screen.best, Some(s(3840, 2160, 30)));
    }

    #[test]
    fn fit_is_largest_inside_the_area_at_the_current_rate() {
        let current = Some(s(1920, 1080, 60));
        let screen = choose(report(current, &LIST, (1500.0, 900.0)));
        assert_eq!(screen.fit, Some(s(1280, 720, 60)));
        let screen = choose(report(Some(s(1920, 1080, 30)), &LIST, (1500.0, 900.0)));
        assert_eq!(screen.fit, Some(s(1280, 720, 30)));
        let screen = choose(report(current, &LIST, (1920.4, 1079.6)));
        assert_eq!(screen.fit, Some(s(1920, 1080, 60)));
    }

    #[test]
    fn fit_without_the_current_rate_takes_the_nearest_below_else_the_lowest() {
        let screen = choose(report(Some(s(1920, 1080, 50)), &LIST, (1500.0, 900.0)));
        assert_eq!(screen.fit, Some(s(1280, 720, 30)));
        let screen = choose(report(Some(s(1920, 1080, 25)), &LIST, (1500.0, 900.0)));
        assert_eq!(screen.fit, Some(s(1280, 720, 30)));
        let screen = choose(report(None, &LIST, (1100.0, 800.0)));
        assert_eq!(screen.fit, Some(s(1024, 768, 60)));
    }

    #[test]
    fn fit_in_a_tiny_window_is_the_smallest() {
        let screen = choose(report(None, &LIST, (400.0, 300.0)));
        assert_eq!(screen.fit, Some(s(1024, 768, 60)));
    }

    #[test]
    fn non_admins_get_no_choices() {
        let screen = choose(Report {
            host: false,
            muted: false,
            current: Some(s(1280, 720, 30)),
            sizes: None,
            area: Some(Area {
                width: 1000.0,
                height: 700.0,
            }),
        });
        assert_eq!(screen.current, Some(s(1280, 720, 30)));
        assert!(screen.sizes.is_empty());
        assert_eq!((screen.fit, screen.best), (None, None));
    }

    #[test]
    fn drops_nonsense() {
        let bad = [s(0, 720, 30), s(99_999, 720, 30), s(1280, 720, 0), s(800, 600, 30)];
        let screen = choose(report(Some(s(1, 1, 0)), &bad, (f64::NAN, 10.0)));
        assert_eq!(screen.sizes, vec![s(800, 600, 30)]);
        assert_eq!(screen.current, None);
        assert_eq!(screen.fit, None);
    }

    fn a(width: f64, height: f64) -> Area {
        Area { width, height }
    }

    #[test]
    fn window_for_keeps_neko_panels_and_shows_one_pixel_per_point() {
        let big = a(5000.0, 3000.0);
        let window = window_for(s(1280, 720, 30), a(1000.0, 700.0), a(1000.0, 640.0), big);
        assert_eq!(window, a(1280.0, 780.0));
    }

    #[test]
    fn window_for_shrinks_to_the_screen_keeping_shape() {
        let window = window_for(s(3840, 2160, 30), a(1000.0, 700.0), a(1000.0, 640.0), a(1920.0, 1140.0));
        // the picture gets 1920 x 1080 of the 1920 x 1080 left after the 60 point panel
        assert_eq!(window, a(1920.0, 1140.0));
        let window = window_for(s(3840, 2400, 30), a(800.0, 600.0), a(800.0, 600.0), a(1000.0, 1000.0));
        assert_eq!(window, a(1000.0, 625.0));
    }

    #[test]
    fn reports_without_host_or_muted_still_load() {
        let r: Report = serde_json::from_str(r#"{"current":null,"sizes":null,"area":null}"#).unwrap();
        assert!(!r.host && !r.muted);
    }

    #[test]
    fn ids_round_trip() {
        let size = s(1920, 1080, 60);
        assert_eq!(size.id(), "screen:1920x1080@60");
        assert_eq!(Size::from_id(&size.id()), Some(size));
        assert_eq!(Size::from_id(&size.alias("fit")), Some(size));
        assert_eq!(Size::from_id("screen:1920x@60"), None);
        assert_eq!(Size::from_id("server:x"), None);
    }
}
