//! One coalesced damage rectangle. Dropping intermediate frames cannot lose pixels.
use ironrdp::{pdu::geometry::InclusiveRectangle, session::image::DecodedImage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}
impl Region {
    pub fn full(width: u16, height: u16) -> Self {
        Self {
            x: 0,
            y: 0,
            width: usize::from(width),
            height: usize::from(height),
        }
    }
    pub fn from_rdp(rect: InclusiveRectangle, width: u16, height: u16) -> Option<Self> {
        let left = usize::from(rect.left).min(usize::from(width));
        let top = usize::from(rect.top).min(usize::from(height));
        let right = (usize::from(rect.right) + 1).min(usize::from(width));
        let bottom = (usize::from(rect.bottom) + 1).min(usize::from(height));
        (right > left && bottom > top).then_some(Self {
            x: left,
            y: top,
            width: right.saturating_sub(left),
            height: bottom.saturating_sub(top),
        })
    }
    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }
}

pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub region: Region,
    pub rgba: Vec<u8>,
}
impl Frame {
    pub fn capture(image: &DecodedImage, mut region: Region, pending: Option<&Self>) -> Self {
        if let Some(old) = pending {
            region = if old.width == image.width() && old.height == image.height() {
                region.union(old.region)
            } else {
                Region::full(image.width(), image.height())
            };
        }
        let stride = usize::from(image.width()) * 4;
        let mut rgba = Vec::with_capacity(region.width * region.height * 4);
        for row in region.y..region.y + region.height {
            let start = row * stride + region.x * 4;
            rgba.extend_from_slice(&image.data()[start..start + region.width * 4]);
        }
        Self {
            width: image.width(),
            height: image.height(),
            region,
            rgba,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unread_damage_is_merged_and_resize_forces_full_refresh() {
        let image = DecodedImage::new(
            ironrdp::graphics::image_processing::PixelFormat::RgbA32,
            640,
            480,
        );
        let one = Frame::capture(
            &image,
            Region {
                x: 10,
                y: 20,
                width: 2,
                height: 3,
            },
            None,
        );
        assert_eq!(one.rgba.len(), 24);
        let two = Frame::capture(
            &image,
            Region {
                x: 30,
                y: 40,
                width: 2,
                height: 3,
            },
            Some(&one),
        );
        assert_eq!(
            two.region,
            Region {
                x: 10,
                y: 20,
                width: 22,
                height: 23
            }
        );
        let larger = DecodedImage::new(
            ironrdp::graphics::image_processing::PixelFormat::RgbA32,
            800,
            600,
        );
        let resized = Frame::capture(
            &larger,
            Region {
                x: 1,
                y: 1,
                width: 1,
                height: 1,
            },
            Some(&two),
        );
        assert_eq!(resized.rgba.len(), 800 * 600 * 4);
    }
}
