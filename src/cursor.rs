//! Bound retained server cursors, including shapes cached inside the engine.
use anyhow::{Result, ensure};
use ironrdp::graphics::pointer::DecodedPointer;
use std::sync::{Arc, Weak};

#[derive(Default)]
pub struct Budget(Vec<Weak<DecodedPointer>>);
impl Budget {
    pub fn admit(&mut self, pointer: &Arc<DecodedPointer>) -> Result<()> {
        ensure!(
            pointer.width <= 512
                && pointer.height <= 512
                && (pointer.width > 0 || pointer.height == 0)
                && (pointer.height > 0 || pointer.width == 0)
                && (pointer.hotspot_x < pointer.width
                    || (pointer.width == 0 && pointer.hotspot_x == 0))
                && (pointer.hotspot_y < pointer.height
                    || (pointer.height == 0 && pointer.hotspot_y == 0))
                && pointer.bitmap_data.len()
                    == usize::from(pointer.width) * usize::from(pointer.height) * 4,
            "Unsupported remote cursor size."
        );
        self.0.retain(|pointer| pointer.strong_count() > 0);
        if !self
            .0
            .iter()
            .any(|old| std::ptr::eq(old.as_ptr(), Arc::as_ptr(pointer)))
        {
            self.0.push(Arc::downgrade(pointer));
        }
        ensure!(self.0.len() <= 64, "Server cursor cache exceeds 64 shapes.");
        let bytes: usize = self
            .0
            .iter()
            .filter_map(Weak::upgrade)
            .map(|pointer| pointer.bitmap_data.len())
            .sum();
        ensure!(
            bytes <= 16 * 1024 * 1024,
            "Server cursor cache exceeds 16 MiB."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shape(width: u16) -> Arc<DecodedPointer> {
        Arc::new(DecodedPointer {
            width,
            height: width,
            hotspot_x: 0,
            hotspot_y: 0,
            bitmap_data: vec![0; usize::from(width).pow(2) * 4],
        })
    }
    #[test]
    fn cached_shapes_are_bounded_but_reused_and_replaced_shapes_are_allowed() {
        let mut budget = Budget::default();
        let mut retained = Vec::new();
        for _ in 0..64 {
            let pointer = shape(1);
            budget.admit(&pointer).unwrap();
            budget.admit(&pointer).unwrap();
            retained.push(pointer);
        }
        assert!(budget.admit(&shape(1)).is_err());
        retained.clear();
        budget.admit(&shape(1)).unwrap();
        let mut budget = Budget::default();
        let mut retained = Vec::new();
        for _ in 0..16 {
            let pointer = shape(512);
            budget.admit(&pointer).unwrap();
            retained.push(pointer);
        }
        assert!(budget.admit(&shape(512)).is_err());
    }
}

#[cfg(test)]
mod malformed_tests {
    use super::*;
    #[test]
    fn malformed_hotspots_dimensions_and_pixel_lengths_are_rejected() {
        for (width, height, x, y, length) in [
            (1, 1, 1, 0, 4),
            (1, 1, 0, 1, 4),
            (0, 1, 0, 0, 0),
            (513, 1, 0, 0, 2052),
            (2, 2, 0, 0, 15),
        ] {
            let pointer = Arc::new(DecodedPointer {
                width,
                height,
                hotspot_x: x,
                hotspot_y: y,
                bitmap_data: vec![0; length],
            });
            assert!(Budget::default().admit(&pointer).is_err());
        }
        Budget::default()
            .admit(&Arc::new(DecodedPointer::new_invisible()))
            .unwrap();
    }
}
