//! Minimal local stand-in for the (unpublished) `webrender_api` crate.
//!
//! The PurpleOS Firefox app does not actually run WebRender. It builds display
//! lists only to count rectangles for its status bar, then paints directly into
//! an ARGB32 surface. This stub provides exactly the API surface the app uses,
//! so the tree builds from crates.io without a vendored Gecko checkout.

#![allow(dead_code)]

pub mod units {
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct LayoutPoint {
        pub x: f32,
        pub y: f32,
    }

    impl LayoutPoint {
        #[inline]
        pub const fn new(x: f32, y: f32) -> Self {
            Self { x, y }
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct LayoutSize {
        pub width: f32,
        pub height: f32,
    }

    impl LayoutSize {
        #[inline]
        pub const fn new(width: f32, height: f32) -> Self {
            Self { width, height }
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct LayoutRect {
        pub min: LayoutPoint,
        pub max: LayoutPoint,
    }

    impl LayoutRect {
        #[inline]
        pub fn from_origin_and_size(origin: LayoutPoint, size: LayoutSize) -> Self {
            Self {
                min: origin,
                max: LayoutPoint::new(origin.x + size.width, origin.y + size.height),
            }
        }

        #[inline]
        pub fn width(&self) -> f32 {
            self.max.x - self.min.x
        }

        #[inline]
        pub fn height(&self) -> f32 {
            self.max.y - self.min.y
        }
    }
}

use units::{LayoutRect, LayoutPoint, LayoutSize};

/// sRGB color with premultiplied-alpha-free float channels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColorF {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl ColorF {
    #[inline]
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PipelineId(pub u32, pub u32);

#[derive(Clone, Copy, Debug, Default)]
pub struct SpaceAndClipInfo {
    pub spatial_id: u64,
    pub clip_id: u64,
}

impl SpaceAndClipInfo {
    #[inline]
    pub fn root_scroll(_pipeline: PipelineId) -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CommonItemProperties {
    pub clip_rect: LayoutRect,
    pub spatial_id: u64,
    pub clip_id: u64,
}

impl CommonItemProperties {
    #[inline]
    pub fn new(clip_rect: LayoutRect, info: SpaceAndClipInfo) -> Self {
        Self {
            clip_rect,
            spatial_id: info.spatial_id,
            clip_id: info.clip_id,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum DisplayItem {
    Rectangle(LayoutRect),
}

#[derive(Clone, Copy, Debug)]
pub struct DisplayItemRef {
    item: DisplayItem,
}

impl DisplayItemRef {
    #[inline]
    pub fn item(&self) -> DisplayItem {
        self.item
    }
}

#[derive(Clone, Debug, Default)]
pub struct BuiltDisplayList {
    rect_count: usize,
    pipeline: PipelineId,
}

impl BuiltDisplayList {
    #[inline]
    pub fn iter(&self) -> BuiltDisplayListIter<'_> {
        BuiltDisplayListIter { list: self, idx: 0 }
    }
}

pub struct BuiltDisplayListIter<'a> {
    list: &'a BuiltDisplayList,
    idx: usize,
}

impl<'a> Iterator for BuiltDisplayListIter<'a> {
    type Item = DisplayItemRef;

    fn next(&mut self) -> Option<Self::Item> {
        if self.idx >= self.list.rect_count {
            return None;
        }
        self.idx += 1;
        Some(DisplayItemRef {
            item: DisplayItem::Rectangle(LayoutRect::default()),
        })
    }
}

#[derive(Clone, Debug)]
pub struct DisplayListBuilder {
    pipeline: PipelineId,
    rects: Vec<LayoutRect>,
    begun: bool,
}

impl DisplayListBuilder {
    #[inline]
    pub fn new(pipeline: PipelineId) -> Self {
        Self {
            pipeline,
            rects: Vec::new(),
            begun: false,
        }
    }

    #[inline]
    pub fn begin(&mut self, _capacity: f32) {
        self.begun = true;
    }

    #[inline]
    pub fn push_rect(
        &mut self,
        _info: &CommonItemProperties,
        bounds: LayoutRect,
        _color: ColorF,
    ) {
        self.rects.push(bounds);
    }

    #[inline]
    pub fn end(self) -> (PipelineId, BuiltDisplayList) {
        let list = BuiltDisplayList {
            rect_count: self.rects.len(),
            pipeline: self.pipeline,
        };
        (self.pipeline, list)
    }
}

// Keep the imports referenced above explicit for readers of the shim.
const _: fn(LayoutPoint, LayoutSize) -> LayoutRect = |o, s| {
    LayoutRect::from_origin_and_size(o, s)
};
