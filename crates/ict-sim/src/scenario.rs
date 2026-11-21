//! The simulated 16-pin board and its fault scenarios.
//!
//! Pin 0 is the `VCC` rail, pin 15 `GND`. The board matches the companion app's electrical
//! model (`VCC` 3300 mV, `R_ref` 3.3 kΩ, `R_cal` ≈ 140 Ω in the fixture).

use crate::circuit::Part;

/// A fault scenario.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Good,
    Short,
    BadResistor,
    ReversedDiode,
    Open,
    CalShort,
}

impl Scenario {
    pub const ALL: [Self; 6] = [
        Self::Good,
        Self::Short,
        Self::BadResistor,
        Self::ReversedDiode,
        Self::Open,
        Self::CalShort,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Short => "short",
            Self::BadResistor => "bad-resistor",
            Self::ReversedDiode => "reversed-diode",
            Self::Open => "open",
            Self::CalShort => "cal-short",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::Good => "healthy board (golden sample)",
            Self::Short => "solder bridge across the power rail VCC-GND (pins 0-15)",
            Self::BadResistor => "R1 (pins 0-1) is 1.5 kΩ instead of 1 kΩ (+50 %)",
            Self::ReversedDiode => "D1 (pins 6-8) fitted backwards: conducts 8->6, not 6->8",
            Self::Open => "R2 (pins 2-3) open: cold solder joint",
            Self::CalShort => "board removed, one jumper wire across --jumper (calibration)",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// One part of the golden board, as ICT-SCAN PRO lists it.
pub struct Element {
    pub name: &'static str,
    pub pins: (usize, usize),
    /// `"linia"` (power rail) or `"element"`, the app's `typ`.
    pub kind: &'static str,
    pub value: &'static str,
    pub part: Part,
}

const fn r(a: usize, b: usize, ohms: f64) -> Part {
    Part::Resistor { a, b, ohms }
}

const fn diode(anode: usize, cathode: usize, vf_mv: f64, rs_ohm: f64) -> Part {
    Part::Diode {
        anode,
        cathode,
        vf_mv,
        rs_ohm,
    }
}

const SIGNAL_DIODE_VF_MV: f64 = 620.0;
const LED_VF_MV: f64 = 1850.0;
/// A solder bridge or jumper wire.
const SHORT_OHM: f64 = 0.05;

/// The healthy board.
pub fn golden_board() -> Vec<Element> {
    vec![
        Element {
            name: "VCC-GND",
            pins: (0, 15),
            kind: "linia",
            value: "10 kΩ load",
            part: r(0, 15, 10_000.0),
        },
        Element {
            name: "R1",
            pins: (0, 1),
            kind: "element",
            value: "1 kΩ pull-up",
            part: r(0, 1, 1_000.0),
        },
        Element {
            name: "R2",
            pins: (2, 3),
            kind: "element",
            value: "2.2 kΩ",
            part: r(2, 3, 2_200.0),
        },
        Element {
            name: "R3",
            pins: (4, 5),
            kind: "element",
            value: "470 Ω",
            part: r(4, 5, 470.0),
        },
        Element {
            name: "D1",
            pins: (6, 8),
            kind: "element",
            value: "1N4148, anode 6",
            part: diode(6, 8, SIGNAL_DIODE_VF_MV, 15.0),
        },
        Element {
            name: "R4",
            pins: (9, 10),
            kind: "element",
            value: "4.7 kΩ",
            part: r(9, 10, 4_700.0),
        },
        Element {
            name: "D2",
            pins: (11, 12),
            kind: "element",
            value: "red LED, anode 11",
            part: diode(11, 12, LED_VF_MV, 20.0),
        },
        Element {
            name: "R5",
            pins: (13, 14),
            kind: "element",
            value: "330 Ω",
            part: r(13, 14, 330.0),
        },
    ]
}

/// How `element` is actually fitted in `scenario` (for the startup log).
pub fn fitted_value(scenario: Scenario, element: &Element) -> String {
    match (scenario, element.name) {
        (Scenario::Short, "VCC-GND") => {
            format!("{} + 0.05 Ω solder bridge  <- FAULT", element.value)
        }
        (Scenario::BadResistor, "R1") => "1.5 kΩ pull-up  <- FAULT (should be 1 kΩ)".to_owned(),
        (Scenario::ReversedDiode, "D1") => "1N4148, anode 8  <- FAULT (reversed)".to_owned(),
        (Scenario::Open, "R2") => "open  <- FAULT (cold joint; should be 2.2 kΩ)".to_owned(),
        _ => element.value.to_owned(),
    }
}

/// Netlist for `scenario`. `rail_cap_f` sits across `VCC-GND` on boards that are fitted.
pub fn parts(scenario: Scenario, rail_cap_f: f64, jumper: (usize, usize)) -> Vec<Part> {
    if scenario == Scenario::CalShort {
        return vec![r(jumper.0, jumper.1, SHORT_OHM)];
    }
    let mut parts: Vec<Part> = golden_board()
        .into_iter()
        .filter_map(|e| match (scenario, e.name) {
            (Scenario::BadResistor, "R1") => Some(r(0, 1, 1_500.0)),
            (Scenario::ReversedDiode, "D1") => Some(diode(8, 6, SIGNAL_DIODE_VF_MV, 15.0)),
            (Scenario::Open, "R2") => None,
            _ => Some(e.part),
        })
        .collect();
    if scenario == Scenario::Short {
        parts.push(r(0, 15, SHORT_OHM));
    }
    if rail_cap_f > 0.0 {
        parts.push(Part::Capacitor {
            a: 0,
            b: 15,
            farads: rail_cap_f,
        });
    }
    parts
}
