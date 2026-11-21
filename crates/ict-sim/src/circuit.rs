//! Nodal-analysis model of the fixture plus the board under test.
//!
//! Nodes: the 16 fixture pins and the ADC tap. Fixed rails: `VCC` (3300 mV) and `GND`.
//! Fixture: `VCC —R_ref— tap —mux A— pin a … pin b —mux B— GND`; the ADC reads the tap.
//! Parts: resistors, piecewise-linear diodes (`Vf` + series `Rs` when conducting, open when
//! not) and capacitors (backward-Euler companion model, so rails charge realistically).
//! Every pin also leaks 1 GΩ to `GND` so floating nodes keep the system solvable.

/// Fixture pins.
pub const PINS: usize = ict_core::protocol::CHANNELS;
const TAP: usize = PINS;
const NODES: usize = PINS + 1;

/// Supply (and open-circuit tap) voltage.
pub const VCC_MV: f64 = 3300.0;
/// Divider reference resistor.
pub const R_REF_OHM: f64 = 3300.0;
/// On-resistance (+ wiring) of mux A and of mux B; together the app's `R_cal` ≈ 140 Ω.
pub const R_MUX_OHM: f64 = 70.0;

const G_LEAK: f64 = 1e-9;
const G_DIODE_OFF: f64 = 1e-9;
/// First transient step after a change; later steps double.
const FIRST_STEP_S: f64 = 10e-6;
/// Step used to read the present state back without moving it.
const READBACK_STEP_S: f64 = 1e-9;

/// One component between two pins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// Resistor.
    Resistor { a: usize, b: usize, ohms: f64 },
    /// Diode conducting from `anode` to `cathode`.
    Diode {
        anode: usize,
        cathode: usize,
        vf_mv: f64,
        rs_ohm: f64,
    },
    /// Capacitor.
    Capacitor { a: usize, b: usize, farads: f64 },
}

/// The simulated circuit and its transient state.
pub struct Circuit {
    parts: Vec<Part>,
    /// Voltage across each part (only meaningful for capacitors), `a - b`, mV.
    cap_mv: Vec<f64>,
    /// Conducting state of each part (only meaningful for diodes); warm start for the solver.
    diode_on: Vec<bool>,
    /// Time the state refers to.
    t_us: u64,
    /// Connected `(source, sink)` pins, `None` while `MUX_EN` is HIGH.
    connection: Option<(usize, usize)>,
    has_caps: bool,
}

impl Circuit {
    pub fn new(parts: Vec<Part>) -> Self {
        let has_caps = parts.iter().any(|p| matches!(p, Part::Capacitor { .. }));
        let n = parts.len();
        Self {
            parts,
            cap_mv: vec![0.0; n],
            diode_on: vec![false; n],
            t_us: 0,
            connection: None,
            has_caps,
        }
    }

    /// Switches the muxes at `now_us` (after integrating up to it).
    pub fn connect(&mut self, now_us: u64, connection: Option<(usize, usize)>) {
        self.advance_to(now_us);
        self.connection = connection;
    }

    /// Tap voltage at `now_us`.
    pub fn tap_mv(&mut self, now_us: u64) -> f64 {
        self.advance_to(now_us);
        if self.has_caps {
            // `advance_to` left the state at `now_us`; a 1 ns step reads it back (capacitors
            // act as voltage sources holding their charge).
            self.solve(Some(READBACK_STEP_S))[TAP]
        } else {
            self.solve(None)[TAP]
        }
    }

    fn advance_to(&mut self, now_us: u64) {
        if !self.has_caps || now_us <= self.t_us {
            self.t_us = self.t_us.max(now_us);
            return;
        }
        #[allow(clippy::cast_precision_loss, reason = "µs gaps are far below 2^52")]
        let mut remaining = (now_us - self.t_us) as f64 * 1e-6;
        let mut step = FIRST_STEP_S;
        while remaining > 0.0 {
            let dt = step.min(remaining);
            let v = self.solve(Some(dt));
            for (i, part) in self.parts.iter().enumerate() {
                if let Part::Capacitor { a, b, .. } = *part {
                    self.cap_mv[i] = v[a] - v[b];
                }
            }
            remaining -= dt;
            step *= 2.0;
        }
        self.t_us = now_us;
    }

    /// DC solve (`dt = None`, capacitors open) or one backward-Euler step of `dt` seconds.
    fn solve(&mut self, dt: Option<f64>) -> [f64; NODES] {
        let mut v = [0.0; NODES];
        // Piecewise-linear diodes: iterate on/off states until consistent.
        for _ in 0..32 {
            v = self.solve_linear(dt);
            let mut changed = false;
            for (i, part) in self.parts.iter().enumerate() {
                if let Part::Diode {
                    anode,
                    cathode,
                    vf_mv,
                    ..
                } = *part
                {
                    let drop = v[anode] - v[cathode];
                    let on = if self.diode_on[i] {
                        drop >= vf_mv
                    } else {
                        drop > vf_mv
                    };
                    if on != self.diode_on[i] {
                        self.diode_on[i] = on;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        v
    }

    fn solve_linear(&self, dt: Option<f64>) -> [f64; NODES] {
        let mut g = [[0.0; NODES]; NODES];
        let mut rhs = [0.0; NODES];

        let conductance = |g: &mut [[f64; NODES]; NODES], a: usize, b: usize, s: f64| {
            g[a][a] += s;
            g[b][b] += s;
            g[a][b] -= s;
            g[b][a] -= s;
        };

        for (i, row) in g.iter_mut().enumerate().take(PINS) {
            row[i] += G_LEAK;
        }
        // VCC —R_ref— tap
        g[TAP][TAP] += 1.0 / R_REF_OHM;
        rhs[TAP] += VCC_MV / R_REF_OHM;
        if let Some((a, b)) = self.connection {
            conductance(&mut g, TAP, a, 1.0 / R_MUX_OHM);
            g[b][b] += 1.0 / R_MUX_OHM;
        }

        for (i, part) in self.parts.iter().enumerate() {
            match *part {
                Part::Resistor { a, b, ohms } => conductance(&mut g, a, b, 1.0 / ohms),
                Part::Diode {
                    anode,
                    cathode,
                    vf_mv,
                    rs_ohm,
                } => {
                    if self.diode_on[i] {
                        let s = 1.0 / rs_ohm;
                        conductance(&mut g, anode, cathode, s);
                        rhs[anode] += s * vf_mv;
                        rhs[cathode] -= s * vf_mv;
                    } else {
                        conductance(&mut g, anode, cathode, G_DIODE_OFF);
                    }
                }
                Part::Capacitor { a, b, farads } => {
                    if let Some(dt) = dt {
                        let s = farads / dt;
                        conductance(&mut g, a, b, s);
                        rhs[a] += s * self.cap_mv[i];
                        rhs[b] -= s * self.cap_mv[i];
                    }
                }
            }
        }
        gauss(g, rhs)
    }
}

/// Solves `g · x = rhs` by Gaussian elimination with partial pivoting.
#[allow(
    clippy::needless_range_loop,
    reason = "dense matrix code reads clearer with indices"
)]
fn gauss(mut g: [[f64; NODES]; NODES], mut rhs: [f64; NODES]) -> [f64; NODES] {
    for col in 0..NODES {
        let pivot = (col..NODES)
            .max_by(|&i, &j| g[i][col].abs().total_cmp(&g[j][col].abs()))
            .unwrap_or(col);
        g.swap(col, pivot);
        rhs.swap(col, pivot);
        let p = g[col][col];
        if p.abs() < 1e-30 {
            continue;
        }
        for row in col + 1..NODES {
            let f = g[row][col] / p;
            if f != 0.0 {
                for k in col..NODES {
                    g[row][k] -= f * g[col][k];
                }
                rhs[row] -= f * rhs[col];
            }
        }
    }
    let mut x = [0.0; NODES];
    for row in (0..NODES).rev() {
        let mut acc = rhs[row];
        for k in row + 1..NODES {
            acc -= g[row][k] * x[k];
        }
        let p = g[row][row];
        x[row] = if p.abs() < 1e-30 { 0.0 } else { acc / p };
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(parts: Vec<Part>, a: usize, b: usize) -> f64 {
        let mut c = Circuit::new(parts);
        c.connect(0, Some((a, b)));
        c.tap_mv(1_000_000)
    }

    fn divider(ohms: f64) -> f64 {
        VCC_MV * (ohms + 2.0 * R_MUX_OHM) / (R_REF_OHM + ohms + 2.0 * R_MUX_OHM)
    }

    #[test]
    fn open_reads_vcc_and_short_reads_r_cal_divider() {
        assert!((tap(vec![], 0, 1) - VCC_MV).abs() < 0.1);
        let short = vec![Part::Resistor {
            a: 0,
            b: 15,
            ohms: 0.05,
        }];
        // App: VCC * R_cal / (R_ref + R_cal) with R_cal = 140 Ω -> 134 mV.
        assert!((tap(short, 0, 15) - divider(0.05)).abs() < 0.1);
        assert!((divider(0.0) - 134.3).abs() < 0.1);
    }

    #[test]
    fn resistor_reads_its_divider_both_ways() {
        let r = vec![Part::Resistor {
            a: 4,
            b: 5,
            ohms: 1000.0,
        }];
        assert!((tap(r.clone(), 4, 5) - divider(1000.0)).abs() < 0.1);
        assert!((tap(r, 5, 4) - divider(1000.0)).abs() < 0.1);
    }

    #[test]
    fn diode_conducts_one_way_only() {
        let d = vec![Part::Diode {
            anode: 6,
            cathode: 8,
            vf_mv: 620.0,
            rs_ohm: 15.0,
        }];
        let fwd = tap(d.clone(), 6, 8);
        assert!(fwd > 650.0 && fwd < 800.0, "forward {fwd}");
        assert!((tap(d, 8, 6) - VCC_MV).abs() < 1.0);
    }

    #[test]
    fn capacitor_charges_with_rc_time_constant() {
        let parts = vec![
            Part::Resistor {
                a: 0,
                b: 15,
                ohms: 10_000.0,
            },
            Part::Capacitor {
                a: 0,
                b: 15,
                farads: 1e-6,
            },
        ];
        let mut c = Circuit::new(parts);
        c.connect(0, Some((0, 15)));
        let early = c.tap_mv(100);
        let late = c.tap_mv(50_000);
        let fin = divider(10_000.0);
        assert!(early < fin * 0.5, "early {early}");
        assert!((late - fin).abs() < 2.0, "late {late} vs {fin}");
        // Disconnected, it discharges through the 10 kΩ rail load.
        c.connect(50_000, None);
        c.connect(200_000, Some((0, 15)));
        assert!(c.tap_mv(200_010) < fin * 0.5);
    }
}
