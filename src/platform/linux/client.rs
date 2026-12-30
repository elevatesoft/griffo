#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ClientArea {
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub pixel_width: i32,
    pub pixel_height: i32,
}

impl ClientArea {
    pub fn new(width: i32, height: i32, scale: f64) -> Option<Self> {
        (width > 0 && height > 0 && scale.is_finite() && scale > 0.0).then(|| Self {
            width,
            height,
            scale,
            pixel_width: (f64::from(width) * scale).ceil() as i32,
            pixel_height: (f64::from(height) * scale).ceil() as i32,
        })
    }

    pub fn outer(self) -> (f64, f64) {
        (
            f64::from(self.pixel_width) / self.scale,
            f64::from(self.pixel_height) / self.scale,
        )
    }

    pub fn radius(self, x: f64, y: f64) -> f64 {
        let (outer_width, outer_height) = self.outer();
        x.max(outer_width - x).hypot(y.max(outer_height - y)) + 1.0 / self.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outward_bounds_cover_the_last_fractional_pixel() {
        for (scale, physical) in [(1.0, (681, 927)), (1.25, (852, 1159)), (2.0, (1362, 1854))] {
            let area = ClientArea::new(681, 927, scale).unwrap();
            assert_eq!((area.pixel_width, area.pixel_height), physical);
            let outer = area.outer();
            assert!(outer.0 >= 681.0 && outer.1 >= 927.0);
            assert!(area.radius(28.0, 23.0) > (outer.0 - 28.0).hypot(outer.1 - 23.0));
        }
        assert_ne!(
            ClientArea::new(681, 927, 1.0),
            ClientArea::new(681, 927, 1.25)
        );
        assert_ne!(
            ClientArea::new(681, 927, 1.25),
            ClientArea::new(921, 927, 1.25)
        );
    }
}
