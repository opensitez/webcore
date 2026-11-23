//! `filter` values.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Filter ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CssFilters {
    pub ops: Vec<FilterOp>,
    /// Bit `i` set: `ops[i]` is a `drop-shadow()` whose color is (or derives
    /// from) `currentcolor`. Filter Effects 1 §tainted-filter-primitives:
    /// such a shadow taints the input of the `url()` filters after it.
    pub current_color_shadows: u32,
}

impl CssFilters {
    pub(crate) fn can_interpolate(&self, other: &Self) -> bool {
        self.ops
            .iter()
            .zip(&other.ops)
            .all(|(from, to)| std::mem::discriminant(from) == std::mem::discriminant(to))
    }

    pub(crate) fn interpolate(&self, other: &Self, progress: f32) -> Option<Self> {
        if !self.can_interpolate(other) {
            return None;
        }
        let count = self.ops.len().max(other.ops.len());
        let mut ops = Vec::with_capacity(count);
        for index in 0..count {
            let from = self.ops.get(index);
            let to = other.ops.get(index);
            let from_identity;
            let to_identity;
            let from = match from {
                Some(op) => op,
                None => {
                    from_identity = to?.interpolation_identity();
                    &from_identity
                }
            };
            let to = match to {
                Some(op) => op,
                None => {
                    to_identity = from.interpolation_identity();
                    &to_identity
                }
            };
            ops.push(from.interpolate(to, progress)?);
        }
        // An interpolated color is a mix that includes `currentcolor`.
        Some(Self { ops, current_color_shadows: self.current_color_shadows | other.current_color_shadows })
    }

    /// Filter Effects 1 §15.4: matching functions accumulate pairwise (the
    /// shorter list padded with initial values) as `a + b - initial`.
    pub(crate) fn accumulate(&self, other: &Self) -> Option<Self> {
        if !self.can_interpolate(other) {
            return None;
        }
        let ops = (0..self.ops.len().max(other.ops.len())).map(|index| {
            match (self.ops.get(index), other.ops.get(index)) {
                (Some(a), Some(b)) => a.accumulate(b),
                (Some(op), None) | (None, Some(op)) => Some(op.clone()),
                (None, None) => None,
            }
        }).collect::<Option<Vec<_>>>()?;
        Some(Self { ops, current_color_shadows: self.current_color_shadows | other.current_color_shadows })
    }

    /// Resolved filter lengths serialize in pixels, so explicit inheritance
    /// cannot reinterpret the parent's relative units in the child's context.
    pub(crate) fn to_css(&self) -> String {
        if self.ops.is_empty() {
            return "none".into();
        }
        self.ops
            .iter()
            .map(|op| match op {
                FilterOp::Blur(v) => format!("blur({v}px)"),
                FilterOp::Brightness(v) => format!("brightness({v})"),
                FilterOp::Contrast(v) => format!("contrast({v})"),
                FilterOp::Grayscale(v) => format!("grayscale({v})"),
                FilterOp::HueRotate(v) => format!("hue-rotate({v}deg)"),
                FilterOp::Invert(v) => format!("invert({v})"),
                FilterOp::Opacity(v) => format!("opacity({v})"),
                FilterOp::Saturate(v) => format!("saturate({v})"),
                FilterOp::Sepia(v) => format!("sepia({v})"),
                FilterOp::DropShadow {
                    dx,
                    dy,
                    blur,
                    color,
                } => {
                    let color = if color.a == 255 {
                        format!("rgb({}, {}, {})", color.r, color.g, color.b)
                    } else {
                        format!(
                            "rgba({}, {}, {}, {})",
                            color.r,
                            color.g,
                            color.b,
                            color.a as f32 / 255.0
                        )
                    };
                    format!("drop-shadow({color} {dx}px {dy}px {blur}px)")
                }
                FilterOp::Url(url) => format!("url(\"{}\")", url.replace('\\', "\\\\").replace('"', "\\\"")),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FilterOp {
    Blur(f32),
    Brightness(f32),
    Contrast(f32),
    Grayscale(f32),
    HueRotate(f32),
    Invert(f32),
    Opacity(f32),
    Saturate(f32),
    Sepia(f32),
    DropShadow {
        dx: f32,
        dy: f32,
        blur: f32,
        color: Color,
    },
    /// Filter Effects 1 `<url>`: a reference to an SVG `<filter>` element,
    /// resolved at paint time. A reference that names no `<filter>` makes the
    /// whole chain a no-op.
    Url(String),
}

impl FilterOp {
    /// Filter Effects 1: interpolation identities differ from omitted arguments.
    fn interpolation_identity(&self) -> Self {
        match self {
            Self::Blur(_) => Self::Blur(0.0),
            Self::Brightness(_) => Self::Brightness(1.0),
            Self::Contrast(_) => Self::Contrast(1.0),
            Self::Grayscale(_) => Self::Grayscale(0.0),
            Self::HueRotate(_) => Self::HueRotate(0.0),
            Self::Invert(_) => Self::Invert(0.0),
            Self::Opacity(_) => Self::Opacity(1.0),
            Self::Saturate(_) => Self::Saturate(1.0),
            Self::Sepia(_) => Self::Sepia(0.0),
            Self::DropShadow { .. } => Self::DropShadow {
                dx: 0.0,
                dy: 0.0,
                blur: 0.0,
                color: Color::TRANSPARENT,
            },
            Self::Url(url) => Self::Url(url.clone()),
        }
    }

    fn accumulate(&self, other: &Self) -> Option<Self> {
        if let (Self::DropShadow { dx: ax, dy: ay, blur: ab, color: ac },
            Self::DropShadow { dx: bx, dy: by, blur: bb, color: bc }) = (self, other)
        {
            return Some(Self::DropShadow { dx: ax + bx, dy: ay + by, blur: (ab + bb).max(0.0),
                color: crate::types::animation_composition::add_srgb_colors(*ac, *bc) });
        }
        if std::mem::discriminant(self) != std::mem::discriminant(other) {
            return None;
        }
        let value = |op: &Self| match op {
            Self::Blur(v) | Self::Brightness(v) | Self::Contrast(v) | Self::Grayscale(v)
            | Self::HueRotate(v) | Self::Invert(v) | Self::Opacity(v) | Self::Saturate(v)
            | Self::Sepia(v) => *v,
            Self::DropShadow { .. } | Self::Url(_) => 0.0,
        };
        let sum = value(self) + value(other) - value(&self.interpolation_identity());
        let target = match self {
            Self::Blur(_) => Self::Blur(sum),
            Self::Brightness(_) => Self::Brightness(sum),
            Self::Contrast(_) => Self::Contrast(sum),
            Self::Grayscale(_) => Self::Grayscale(sum),
            Self::HueRotate(_) => Self::HueRotate(sum),
            Self::Invert(_) => Self::Invert(sum),
            Self::Opacity(_) => Self::Opacity(sum),
            Self::Saturate(_) => Self::Saturate(sum),
            Self::Sepia(_) => Self::Sepia(sum),
            Self::DropShadow { .. } | Self::Url(_) => return None,
        };
        // A zero-length interpolation applies each function's range clamp.
        target.interpolate(&target, 1.0)
    }

    fn interpolate(&self, other: &Self, progress: f32) -> Option<Self> {
        let mix = |from: f32, to: f32| from + (to - from) * progress;
        Some(match (self, other) {
            (Self::Blur(a), Self::Blur(b)) => Self::Blur(mix(*a, *b).max(0.0)),
            (Self::Brightness(a), Self::Brightness(b)) => Self::Brightness(mix(*a, *b).max(0.0)),
            (Self::Contrast(a), Self::Contrast(b)) => Self::Contrast(mix(*a, *b).max(0.0)),
            (Self::Grayscale(a), Self::Grayscale(b)) => {
                Self::Grayscale(mix(*a, *b).clamp(0.0, 1.0))
            }
            (Self::HueRotate(a), Self::HueRotate(b)) => Self::HueRotate(mix(*a, *b)),
            (Self::Invert(a), Self::Invert(b)) => Self::Invert(mix(*a, *b).clamp(0.0, 1.0)),
            (Self::Opacity(a), Self::Opacity(b)) => Self::Opacity(mix(*a, *b).clamp(0.0, 1.0)),
            (Self::Saturate(a), Self::Saturate(b)) => Self::Saturate(mix(*a, *b).max(0.0)),
            (Self::Sepia(a), Self::Sepia(b)) => Self::Sepia(mix(*a, *b).clamp(0.0, 1.0)),
            (
                Self::DropShadow {
                    dx: ax,
                    dy: ay,
                    blur: ab,
                    color: ac,
                },
                Self::DropShadow {
                    dx: bx,
                    dy: by,
                    blur: bb,
                    color: bc,
                },
            ) => Self::DropShadow {
                dx: mix(*ax, *bx),
                dy: mix(*ay, *by),
                blur: mix(*ab, *bb).max(0.0),
                color: crate::types::animation_helpers::interpolate_srgb_color(*ac, *bc, progress),
            },
            _ => return None,
        })
    }
}
