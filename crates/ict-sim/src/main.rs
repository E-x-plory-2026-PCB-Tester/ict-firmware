//! Host simulator for the ICT-SCAN PRO fixture.
//!
//! Runs the real `ict-core` fixture state machine against a circuit model of a 16-pin test
//! board with selectable faults. Speaks the serial protocol on stdin/stdout (default) or on a
//! serial/PTY device (`--port`); logs go to stderr only. `SIGUSR1` presses the trigger button.

mod board;
mod circuit;
mod scenario;
mod transport;

use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ict_core::{Activity, BoardId, Fixture, FixtureConfig, protocol};

use crate::board::SimBoard;
use crate::circuit::Circuit;
use crate::scenario::{Scenario, golden_board};
use crate::transport::SimSerial;

const USAGE: &str = "\
Usage: ict-sim [OPTIONS]

Simulated ICT-SCAN PRO fixture: the real ict-core engine on a modelled 16-pin board.
Protocol on stdin/stdout unless --port is given; logs on stderr only.

Options:
  -s, --scenario <NAME>  Board under test [default: good]
      --jumper <A-B>     cal-short: pins joined by the jumper wire [default: 3-12]
  -p, --port <PATH>      Serve on a serial/PTY device (e.g. a socat PTY) instead of stdio
      --board-id <ID>    board_id in the JSON [default: SIM-<scenario>]
      --noise-mv <MV>    ADC noise per sample, 1 sigma [default: 4]
      --rail-cap-nf <NF> Capacitance across VCC-GND (pins 0-15) [default: 100]
      --seed <N>         Noise seed [default: 1]
      --instant          Do not pace scans and UART output to real time
      --list             Print the board's parts as ICT-SCAN PRO lista_elementow.json and exit
  -h, --help             Show this help

Trigger button: `kill -USR1 <pid>`, or press Enter in the terminal when using --port.
";

struct Options {
    scenario: Scenario,
    jumper: (usize, usize),
    port: Option<PathBuf>,
    board_id: Option<String>,
    noise_mv: f64,
    rail_cap_nf: f64,
    seed: u64,
    instant: bool,
    list: bool,
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut o = Options {
        scenario: Scenario::Good,
        jumper: (3, 12),
        port: None,
        board_id: None,
        noise_mv: 4.0,
        rail_cap_nf: 100.0,
        seed: 1,
        instant: false,
        list: false,
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), Some(v.to_owned())),
            _ => (arg.clone(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "-h" | "--help" => return Ok(None),
            "-s" | "--scenario" => {
                let name = value()?;
                o.scenario = Scenario::parse(&name).ok_or_else(|| {
                    let names: Vec<&str> = Scenario::ALL.iter().map(|s| s.name()).collect();
                    format!("unknown scenario '{name}' (one of: {})", names.join(", "))
                })?;
            }
            "--jumper" => o.jumper = parse_jumper(&value()?)?,
            "-p" | "--port" => o.port = Some(PathBuf::from(value()?)),
            "--board-id" => o.board_id = Some(value()?),
            "--noise-mv" => o.noise_mv = parse_num(&flag, &value()?)?,
            "--rail-cap-nf" => o.rail_cap_nf = parse_num(&flag, &value()?)?,
            "--seed" => {
                o.seed = value()?
                    .parse()
                    .map_err(|_| "--seed needs an integer".to_owned())?;
            }
            "--instant" => o.instant = true,
            "--list" => o.list = true,
            _ => return Err(format!("unknown argument '{arg}'")),
        }
    }
    Ok(Some(o))
}

fn parse_num(flag: &str, text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => Ok(v),
        _ => Err(format!("{flag} needs a non-negative number, got '{text}'")),
    }
}

fn parse_jumper(text: &str) -> Result<(usize, usize), String> {
    let err = || format!("--jumper needs two different pins 0..=15 as A-B, got '{text}'");
    let (a, b) = text.split_once('-').ok_or_else(err)?;
    let a: usize = a.trim().parse().map_err(|_| err())?;
    let b: usize = b.trim().parse().map_err(|_| err())?;
    if a == b || a >= protocol::CHANNELS || b >= protocol::CHANNELS {
        return Err(err());
    }
    Ok((a, b))
}

/// `lista_elementow.json` for ICT-SCAN PRO; positions are a placeholder grid to move with
/// its pin configurator.
fn elements_json() -> String {
    let items: Vec<String> = golden_board()
        .iter()
        .enumerate()
        .map(|(i, e)| {
            format!(
                r#"    {{"nazwa":"{}","piny":[{},{}],"x":{},"y":{},"typ":"{}"}}"#,
                e.name,
                e.pins.0,
                e.pins.1,
                128 + (i % 4) * 128,
                128 + (i / 4) * 128,
                e.kind
            )
        })
        .collect();
    format!("{{\n  \"elementy\": [\n{}\n  ]\n}}\n", items.join(",\n"))
}

fn describe_board(o: &Options) {
    if o.scenario == Scenario::CalShort {
        eprintln!(
            "ict-sim: no board fitted; jumper wire across pins {}-{}",
            o.jumper.0, o.jumper.1
        );
        return;
    }
    eprintln!("ict-sim: board as fitted (pin 0 = VCC, pin 15 = GND):");
    for e in golden_board() {
        eprintln!(
            "ict-sim:   {:<8} pins {:>2}-{:<2} {}",
            e.name,
            e.pins.0,
            e.pins.1,
            scenario::fitted_value(o.scenario, &e)
        );
    }
    eprintln!("ict-sim:   {:<8} pins  0-15 {} nF", "C-rail", o.rail_cap_nf);
}

fn log_activity(activity: Activity) {
    match activity {
        Activity::Idle => {}
        Activity::Pong => eprintln!("ict-sim: PING -> PONG"),
        Activity::HostScan(s) => eprintln!(
            "ict-sim: SCAN -> 240 readings, scan_ms={} (unsettled pairs: {})",
            s.scan_ms, s.unsettled
        ),
        Activity::ButtonScan(s) => eprintln!(
            "ict-sim: button -> unsolicited scan, scan_ms={} (unsettled pairs: {})",
            s.scan_ms, s.unsettled
        ),
        Activity::ScanCoalesced => {
            eprintln!("ict-sim: SCAN during the button scan -> answered by that scan's line");
        }
        Activity::PressIgnored => {
            eprintln!("ict-sim: button press ignored: host command in progress");
        }
    }
}

fn run(o: &Options) -> Result<(), String> {
    let board_id_text = o
        .board_id
        .clone()
        .unwrap_or_else(|| format!("SIM-{}", o.scenario.name()));
    let board_id = BoardId::new(&board_id_text)
        .ok_or_else(|| "--board-id must be 1..=32 printable ASCII characters".to_owned())?;

    let press = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGUSR1, Arc::clone(&press))
        .map_err(|e| format!("cannot install SIGUSR1 handler: {e}"))?;

    let paced = !o.instant;
    let serial = match &o.port {
        Some(path) => SimSerial::device(path, paced)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?,
        None => SimSerial::stdio(paced),
    };

    let parts = scenario::parts(o.scenario, o.rail_cap_nf * 1e-9, o.jumper);
    let board = SimBoard::new(
        Circuit::new(parts),
        paced,
        o.noise_mv,
        o.seed,
        Arc::clone(&press),
    );

    let pid = std::process::id();
    let wire = o
        .port
        .as_ref()
        .map_or_else(|| "stdin/stdout".to_owned(), |p| p.display().to_string());
    eprintln!(
        "ict-sim: scenario {} ({}), board_id {board_id_text}, protocol on {wire}",
        o.scenario.name(),
        o.scenario.describe()
    );
    describe_board(o);
    if o.port.is_some() && std::io::stdin().is_terminal() {
        eprintln!("ict-sim: trigger button: press Enter here, or `kill -USR1 {pid}`");
        let press = Arc::clone(&press);
        std::thread::spawn(move || {
            for _ in std::io::stdin().lock().lines() {
                press.store(true, Ordering::Relaxed);
            }
        });
    } else {
        eprintln!("ict-sim: trigger button: `kill -USR1 {pid}`");
    }

    let mut fixture = Fixture::new(board, serial, board_id, FixtureConfig::DEFAULT);
    loop {
        let activity = fixture.poll();
        log_activity(activity);
        if activity == Activity::Idle {
            if fixture.serial().is_finished() {
                eprintln!("ict-sim: serial line closed, exiting");
                return Ok(());
            }
            fixture.serial_mut().wait(Duration::from_millis(1));
        }
    }
}

fn main() -> ExitCode {
    let options = match parse_args(std::env::args().skip(1)) {
        Ok(Some(o)) => o,
        Ok(None) => {
            eprint!("{USAGE}");
            eprintln!("\nScenarios:");
            for s in Scenario::ALL {
                eprintln!("  {:<15} {}", s.name(), s.describe());
            }
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("ict-sim: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if options.list {
        print!("{}", elements_json());
        return ExitCode::SUCCESS;
    }
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ict-sim: {e}");
            ExitCode::FAILURE
        }
    }
}
