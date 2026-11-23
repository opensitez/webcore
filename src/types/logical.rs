//! Flow-relative (logical) box properties and their mapping onto physical
//! sides — css-logical-1 §4 and css-writing-modes-4 §6.4.

use super::*;

impl ComputedStyle {
    /// CSS Logical 1 §§1 and 4 map properties using the computed writing
    /// mode and used direction. Root propagation and table-track layout
    /// can already have replaced the computed axes in `text`.
    pub(crate) fn logical_property_axes(&self) -> (WritingMode, Direction) {
        let (mode, direction) = self.rare().root_own_writing
            .unwrap_or((self.text.writing_mode, self.text.direction));
        let upright = self.text.text_orientation == TextOrientation::Upright
            && matches!(mode, WritingMode::VerticalRL | WritingMode::VerticalLR)
            && !matches!(self.box_.display, Display::TableRow | Display::TableRowGroup
                | Display::TableHeaderGroup | Display::TableFooterGroup
                | Display::TableColumn | Display::TableColumnGroup);
        (mode, if upright { Direction::LTR } else { direction })
    }
}

/// A flow-relative box property, as declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalSlot {
    MarginPhysical(PhysicalSide),
    PaddingPhysical(PhysicalSide),
    InsetPhysical(PhysicalSide),
    ScrollPaddingPhysical(PhysicalSide),
    ScrollMarginPhysical(PhysicalSide),
    ScrollPaddingBlockStart,
    ScrollPaddingBlockEnd,
    ScrollPaddingInlineStart,
    ScrollPaddingInlineEnd,
    ScrollMarginBlockStart,
    ScrollMarginBlockEnd,
    ScrollMarginInlineStart,
    ScrollMarginInlineEnd,
    WidthPhysical,
    HeightPhysical,
    MinWidthPhysical,
    MinHeightPhysical,
    MaxWidthPhysical,
    MaxHeightPhysical,
    MarginInlineStart,
    MarginInlineEnd,
    MarginBlockStart,
    MarginBlockEnd,
    PaddingInlineStart,
    PaddingInlineEnd,
    PaddingBlockStart,
    PaddingBlockEnd,
    InsetInlineStart,
    InsetInlineEnd,
    InsetBlockStart,
    InsetBlockEnd,
    BorderInlineStartWidth,
    BorderInlineEndWidth,
    BorderBlockStartWidth,
    BorderBlockEndWidth,
    InlineSize,
    BlockSize,
    MinInlineSize,
    MinBlockSize,
    MaxInlineSize,
    MaxBlockSize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalBorderSlot {
    Physical(PhysicalSide),
    InlineStart,
    InlineEnd,
    BlockStart,
    BlockEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalCornerSlot {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    StartStart,
    StartEnd,
    EndStart,
    EndEnd,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogicalBorderValue {
    pub slot: LogicalBorderSlot,
    pub width: Option<CssLength>,
    pub style: Option<BorderStyle>,
    pub color: Option<Color>,
    pub current_color: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum BorderAspect {
    Width,
    Style,
    Color,
}

/// Deferred writes retain their shared cascade order across value families.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicalSizeAxis {
    Width,
    Height,
    Inline,
    Block,
}

impl LogicalSizeAxis {
    pub fn is_width(self, writing_mode: WritingMode) -> bool {
        match self {
            Self::Width => true,
            Self::Height => false,
            Self::Inline => inline_axis_is_horizontal(writing_mode),
            Self::Block => !inline_axis_is_horizontal(writing_mode),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LogicalDeclaration {
    Length(LogicalSlot, CssLength),
    Border(LogicalBorderValue),
    Corner(LogicalCornerSlot, CssLength, CssLength),
    /// css-borders-4 `corner-*-shape` superellipse parameter (`css::corner_shape`).
    CornerShape(LogicalCornerSlot, f32),
    ContainIntrinsicSize(LogicalSizeAxis, CssLength, bool),
    /// One `overflow-clip-margin-*` side and its checked source value.
    OverflowClipMargin(LogicalBorderSlot, String),
}

/// A physical side of the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalSide {
    Top,
    Right,
    Bottom,
    Left,
}

/// The physical side the inline-start edge names.
///
/// css-writing-modes-4 §6.4: the inline axis is horizontal in a horizontal
/// writing mode and vertical in a vertical one, and `direction` picks which
/// end of that axis is the start.
pub fn inline_start_side(wm: WritingMode, dir: Direction) -> PhysicalSide {
    let rtl = dir == Direction::RTL;
    match wm {
        WritingMode::HorizontalTB => {
            if rtl {
                PhysicalSide::Right
            } else {
                PhysicalSide::Left
            }
        }
        WritingMode::VerticalRL | WritingMode::VerticalLR | WritingMode::SidewaysRL => {
            if rtl {
                PhysicalSide::Bottom
            } else {
                PhysicalSide::Top
            }
        }
        WritingMode::SidewaysLR => {
            if rtl {
                PhysicalSide::Top
            } else {
                PhysicalSide::Bottom
            }
        }
    }
}

/// The physical side the block-start edge names. `direction` has no say in it.
pub fn block_start_side(wm: WritingMode) -> PhysicalSide {
    match wm {
        WritingMode::HorizontalTB => PhysicalSide::Top,
        WritingMode::VerticalRL | WritingMode::SidewaysRL => PhysicalSide::Right,
        WritingMode::VerticalLR | WritingMode::SidewaysLR => PhysicalSide::Left,
    }
}

pub fn opposite(side: PhysicalSide) -> PhysicalSide {
    match side {
        PhysicalSide::Top => PhysicalSide::Bottom,
        PhysicalSide::Bottom => PhysicalSide::Top,
        PhysicalSide::Left => PhysicalSide::Right,
        PhysicalSide::Right => PhysicalSide::Left,
    }
}

/// True when the inline axis runs horizontally, i.e. `inline-size` is `width`.
pub fn inline_axis_is_horizontal(wm: WritingMode) -> bool {
    matches!(wm, WritingMode::HorizontalTB)
}

pub(crate) fn physical_corner(
    slot: LogicalCornerSlot,
    wm: WritingMode,
    dir: Direction,
) -> LogicalCornerSlot {
    use LogicalCornerSlot::*;
    use PhysicalSide::*;
    let block = block_start_side(wm);
    let inline = inline_start_side(wm, dir);
    let (block, inline) = match slot {
        StartStart => (block, inline),
        StartEnd => (block, opposite(inline)),
        EndStart => (opposite(block), inline),
        EndEnd => (opposite(block), opposite(inline)),
        _ => return slot,
    };
    match (block, inline) {
        (Top, Left) | (Left, Top) => TopLeft,
        (Top, Right) | (Right, Top) => TopRight,
        (Bottom, Left) | (Left, Bottom) => BottomLeft,
        (Bottom, Right) | (Right, Bottom) => BottomRight,
        _ => unreachable!("logical axes must be perpendicular"),
    }
}
