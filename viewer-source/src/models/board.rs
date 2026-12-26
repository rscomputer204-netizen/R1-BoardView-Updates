//! Board data model, matching the Python edition (`app/models/board.py`).
//! Coordinates use f64 like Python floats; parts and nets keep insertion order like Python dicts.
use indexmap::IndexMap;

mod geometry;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    #[default]
    Top = 1,
    Bottom = 2,
    Both = 3,
}

impl Layer {
    pub fn name(self) -> &'static str {
        match self {
            Layer::Top => "TOP",
            Layer::Bottom => "BOTTOM",
            Layer::Both => "BOTH",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PinShape {
    Circle = 1,
    #[default]
    Rectangle = 2,
    RoundRect = 3,
    Octagon = 4,
}

/// Index into `Board::pins`.
pub type PinId = usize;

#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    pub part_name: String,
    pub pin_number: String,
    pub net_name: String,
    pub x: f64,
    pub y: f64,
    pub layer: Layer,
    pub width: f64,
    pub height: f64,
    pub shape: PinShape,
    pub is_pin_one: bool,
}

impl Pin {
    pub fn new(
        part_name: impl Into<String>,
        pin_number: impl Into<String>,
        x: f64,
        y: f64,
    ) -> Self {
        Self {
            part_name: part_name.into(),
            pin_number: pin_number.into(),
            net_name: String::new(),
            x,
            y,
            layer: Layer::Top,
            width: 20.0,
            height: 20.0,
            shape: PinShape::Rectangle,
            is_pin_one: false,
        }
    }

    /// The constructor every Python parser uses: an 18 x 18 circle.
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    pub fn circle(
        part: &str,
        number: &str,
        net: &str,
        x: f64,
        y: f64,
        layer: Layer,
        size: f64,
        pin_one: bool,
    ) -> Self {
        Self {
            part_name: part.to_owned(),
            pin_number: number.to_owned(),
            net_name: net.to_owned(),
            x,
            y,
            layer,
            width: size,
            height: size,
            shape: PinShape::Circle,
            is_pin_one: pin_one,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Part {
    pub name: String,
    pub layer: Layer,
    pub x: f64,
    pub y: f64,
    pub rotation: f64,
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
    /// Explicit component envelope supplied by formats with geometry records.
    pub source_box: Option<[f64; 4]>,
    pub pins: Vec<PinId>,
    pub part_type: String,
    pub value: String,
}

impl Part {
    pub fn new(name: impl Into<String>, layer: Layer) -> Self {
        Self {
            name: name.into(),
            layer,
            ..Self::default()
        }
    }

    pub fn has_bbox(&self) -> bool {
        [self.min_x, self.min_y, self.max_x, self.max_y]
            .iter()
            .all(|v| v.is_finite())
            && (self.max_x > self.min_x || self.max_y > self.min_y)
    }
}

/// Python `min()`/`max()` semantics: keep the first value unless a later one is strictly smaller/larger.
pub fn py_min_iter(values: impl Iterator<Item = f64>) -> f64 {
    values
        .reduce(|a, b| if b < a { b } else { a })
        .unwrap_or(0.0)
}

pub fn py_max_iter(values: impl Iterator<Item = f64>) -> f64 {
    values
        .reduce(|a, b| if b > a { b } else { a })
        .unwrap_or(0.0)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Net {
    pub name: String,
    pub pins: Vec<PinId>,
    pub is_ground: bool,
    pub is_power: bool,
}

impl Net {
    pub fn new(name: impl Into<String>) -> Self {
        let mut net = Self {
            name: name.into(),
            ..Self::default()
        };
        let upper = net.name.to_uppercase();
        if ["GND", "GROUND", "VSS", "COM"]
            .iter()
            .any(|g| upper.contains(g))
        {
            net.is_ground = true;
        } else if ["VCC", "VDD", "VBUS", "+3V", "+5V", "+12V", "+1.05V", "PWR"]
            .iter()
            .any(|p| upper.contains(p))
        {
            net.is_power = true;
        }
        net
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TestPoint {
    pub name: String,
    pub net_name: String,
    pub x: f64,
    pub y: f64,
    pub layer: Layer,
    pub radius: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutlineSegment {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Board {
    pub file_path: String,
    pub name: String,
    pub parts: IndexMap<String, Part>,
    pub nets: IndexMap<String, Net>,
    pub pins: Vec<Pin>,
    pub test_points: Vec<TestPoint>,
    pub outlines: Vec<OutlineSegment>,
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Board {
    pub fn new(file_path: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            file_path: file_path.into(),
            name: name.into(),
            ..Self::default()
        }
    }

    /// Python `board.parts[name] = Part(...)`: replaces the value, keeps the original position.
    pub fn set_part(&mut self, part: Part) {
        self.parts.insert(part.name.clone(), part);
    }

    pub fn add_pin(&mut self, pin: Pin) {
        let id = self.pins.len();
        if !pin.part_name.is_empty() {
            self.parts
                .entry(pin.part_name.clone())
                .or_insert_with(|| Part::new(pin.part_name.clone(), pin.layer))
                .pins
                .push(id);
        }
        if !pin.net_name.is_empty() {
            self.nets
                .entry(pin.net_name.clone())
                .or_insert_with(|| Net::new(pin.net_name.clone()))
                .pins
                .push(id);
        }
        self.pins.push(pin);
    }

    pub fn outline_from_points(&mut self, points: &[(f64, f64)]) {
        if points.len() >= 3 {
            for i in 0..points.len() {
                let (x1, y1) = points[i];
                let (x2, y2) = points[(i + 1) % points.len()];
                self.outlines.push(OutlineSegment { x1, y1, x2, y2 });
            }
        }
    }

    /// Fit both the full physical outline and the visible geometry, not just part centres.
    pub fn compute_bounds(&mut self) {
        let mut b = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        let mut include = |x: f64, y: f64| {
            if x.is_finite() && y.is_finite() {
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        };
        for p in self.parts.values().filter(|p| p.has_bbox()) {
            include(p.min_x, p.min_y);
            include(p.max_x, p.max_y);
        }
        for pin in &self.pins {
            include(pin.x, pin.y);
        }
        for tp in &self.test_points {
            include(tp.x, tp.y);
        }
        for edge in &self.outlines {
            include(edge.x1, edge.y1);
            include(edge.x2, edge.y2);
        }
        let [x0, y0, x1, y1] = b;
        (self.min_x, self.min_y, self.max_x, self.max_y) = if x0.is_finite() {
            (x0 - 50.0, y0 - 50.0, x1 + 50.0, y1 + 50.0)
        } else {
            (-100.0, -100.0, 100.0, 100.0)
        };
    }

    pub fn finalize(&mut self) {
        geometry::fit_part_boxes(self);
        self.compute_bounds();
    }
}
