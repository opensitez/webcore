//! Specified paint order and its completed painting sequence.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintPhase { Fill, Stroke, Markers }

impl PaintPhase {
    pub const fn as_str(self) -> &'static str {
        match self { Self::Fill => "fill", Self::Stroke => "stroke", Self::Markers => "markers" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaintOrder {
    phases: [PaintPhase; 3],
    specified_len: u8,
}

impl Default for PaintOrder {
    fn default() -> Self { Self::NORMAL }
}

impl PaintOrder {
    pub const NORMAL: Self = Self {
        phases: [PaintPhase::Fill, PaintPhase::Stroke, PaintPhase::Markers],
        specified_len: 0,
    };

    pub fn from_specified(specified: &[PaintPhase]) -> Option<Self> {
        if specified.is_empty() || specified.len() > 3 { return None; }
        let mut result = Self::NORMAL;
        for (index, phase) in specified.iter().enumerate() {
            if specified[..index].contains(phase) { return None; }
            result.phases[index] = *phase;
        }
        let mut at = specified.len();
        for phase in Self::NORMAL.phases {
            if !specified.contains(&phase) {
                result.phases[at] = phase;
                at += 1;
            }
        }
        result.specified_len = specified.len() as u8;
        Some(result)
    }

    pub fn specified_phases(&self) -> &[PaintPhase] {
        &self.phases[..self.specified_len as usize]
    }

    pub const fn phases(self) -> [PaintPhase; 3] { self.phases }

    pub fn stroke_before_fill(self) -> bool {
        self.phases.iter().position(|phase| *phase == PaintPhase::Stroke)
            < self.phases.iter().position(|phase| *phase == PaintPhase::Fill)
    }

    pub fn to_css(self) -> String {
        if self.specified_len == 0 { return "normal".into(); }
        self.specified_phases().iter().map(|phase| phase.as_str()).collect::<Vec<_>>().join(" ")
    }
}
