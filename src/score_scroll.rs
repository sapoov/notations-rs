//! Keep score views aware of their viewport and app-requested scrolling.

use iced::widget::scrollable::{AbsoluteOffset, Viewport};
use iced::{Point, Size};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum FollowPlayback {
    #[default]
    Off,
    On,
    Suspended,
}

impl FollowPlayback {
    pub fn toggle(self) -> Self {
        match self {
            Self::On => Self::Off,
            Self::Off | Self::Suspended => Self::On,
        }
    }
}

#[derive(Default)]
pub(crate) struct ScoreViewport {
    geometry: Option<ScrollGeometry>,
    expected_offset: Option<AbsoluteOffset>,
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollGeometry {
    pub size: Size,
    pub content: Size,
    pub offset: AbsoluteOffset,
}

impl From<Viewport> for ScrollGeometry {
    fn from(viewport: Viewport) -> Self {
        Self {
            size: viewport.bounds().size(),
            content: viewport.content_bounds().size(),
            offset: viewport.absolute_offset(),
        }
    }
}

impl ScoreViewport {
    pub fn geometry(&self) -> Option<ScrollGeometry> {
        self.geometry
    }

    pub fn clear_request(&mut self) {
        self.expected_offset = None;
    }

    /// Return true when the scroll moved independently of an app request.
    pub fn observe(&mut self, geometry: ScrollGeometry) -> bool {
        let previous = self.geometry.replace(geometry);
        let expected = self.expected_offset.take();
        let Some(previous) = previous else {
            return false;
        };
        previous.size == geometry.size
            && previous.content == geometry.content
            && !close(previous.offset, geometry.offset)
            && !expected.is_some_and(|offset| close(offset, geometry.offset))
    }

    pub fn expect_scroll(&mut self, offset: AbsoluteOffset<Option<f32>>) {
        self.expected_offset = self.geometry.and_then(|geometry| {
            let target = geometry.target(offset);
            (!close(target, geometry.offset)).then_some(target)
        });
    }

    pub fn follow(&self, point: Point) -> Option<AbsoluteOffset<Option<f32>>> {
        // Wait for Iced to acknowledge the current scroll before sending another.
        if self.expected_offset.is_some() {
            return None;
        }
        let geometry = self.geometry?;
        let size = geometry.size;
        let requested = AbsoluteOffset {
            x: reveal_offset(point.x, geometry.offset.x, size.width, size.width / 10.0),
            y: reveal_offset(point.y, geometry.offset.y, size.height, size.height / 10.0),
        };
        let target = geometry.target(requested);
        let x = (!near(target.x, geometry.offset.x)).then_some(target.x);
        let y = (!near(target.y, geometry.offset.y)).then_some(target.y);
        (x.is_some() || y.is_some()).then_some(AbsoluteOffset { x, y })
    }
}

impl ScrollGeometry {
    fn target(self, offset: AbsoluteOffset<Option<f32>>) -> AbsoluteOffset {
        AbsoluteOffset {
            x: offset
                .x
                .unwrap_or(self.offset.x)
                .clamp(0.0, (self.content.width - self.size.width).max(0.0)),
            y: offset
                .y
                .unwrap_or(self.offset.y)
                .clamp(0.0, (self.content.height - self.size.height).max(0.0)),
        }
    }
}

fn near(left: f32, right: f32) -> bool {
    (left - right).abs() < 0.01
}

fn close(left: AbsoluteOffset, right: AbsoluteOffset) -> bool {
    near(left.x, right.x) && near(left.y, right.y)
}

pub(crate) fn reveal_offset(cursor: f32, current: f32, width: f32, space: f32) -> Option<f32> {
    let padding = (2.0 * space).min(width / 4.0);
    if cursor < current + padding {
        let left = (cursor - padding).max(0.0);
        (left < current).then_some(left)
    } else if cursor > current + width - padding {
        Some(cursor - width + padding)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_clamps_at_content_edges_and_acknowledges_its_own_scroll() {
        let mut tracking = ScoreViewport::default();
        let mut viewport = ScrollGeometry {
            size: Size::new(100.0, 200.0),
            content: Size::new(300.0, 400.0),
            offset: AbsoluteOffset { x: 0.0, y: 0.0 },
        };
        assert!(!tracking.observe(viewport));
        assert!(tracking.follow(Point::new(50.0, 100.0)).is_none());

        let target = tracking.follow(Point::new(299.0, 395.0)).unwrap();
        assert_eq!((target.x, target.y), (Some(200.0), Some(200.0)));
        tracking.expect_scroll(target);
        assert!(tracking.follow(Point::new(299.0, 395.0)).is_none());
        viewport.offset = AbsoluteOffset { x: 200.0, y: 200.0 };
        assert!(!tracking.observe(viewport));
        assert!(tracking.follow(Point::new(299.0, 395.0)).is_none());

        viewport.offset.y = 80.0;
        assert!(tracking.observe(viewport));
        assert_eq!(
            tracking.follow(Point::new(299.0, 300.0)).unwrap().y,
            Some(140.0)
        );

        viewport.size.height = 350.0;
        viewport.offset.y = 50.0;
        assert!(
            !tracking.observe(viewport),
            "viewport clamping after resize is not manual scroll"
        );
    }
}
