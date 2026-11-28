#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use esp_backtrace as _;
use esp_hal::analog::adc::{Adc, AdcCalLine, AdcCalScheme, AdcConfig, Attenuation};
use esp_hal::clock::CpuClock;
use esp_hal::delay::Delay;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::main;
use esp_hal::peripherals::ADC1;
use esp_hal::uart::{Config as UartConfig, Uart};
use firmware::{EspBoard, EspSerial};
use ict_core::{BoardId, Fixture, FixtureConfig, protocol};

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

/// `board_id` prefix; the eFuse base MAC follows as 12 hex digits.
const BOARD_ID_PREFIX: &str = "ICT-";

/// Brings the fixture up in its safe state, then runs the `ict-core` state machine forever.
/// Nothing but protocol replies ever reaches UART0.
#[allow(
    clippy::large_stack_frames,
    reason = "the fixture (readings buffer included) lives in main's frame for the whole run"
)]
#[main]
fn main() -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    // Shared MUX_EN is active-LOW: drive it HIGH (both muxes off) before anything else, in
    // particular before any S0..S3 line is driven.
    let mux_en = Output::new(peripherals.GPIO27, Level::High, OutputConfig::default());
    let mux_a = [
        Output::new(peripherals.GPIO32, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO33, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO25, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO26, Level::Low, OutputConfig::default()),
    ];
    let mux_b = [
        Output::new(peripherals.GPIO23, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO22, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO21, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO19, Level::Low, OutputConfig::default()),
    ];
    let button = Input::new(
        peripherals.GPIO14,
        InputConfig::default().with_pull(Pull::Up),
    );

    // ADC1_CH6 on GPIO34. The pin stays uncalibrated so the raw code is visible for the
    // saturation rule; `cal` (eFuse two-point/Vref line fit) converts raw -> mV.
    let mut adc_config = AdcConfig::<ADC1>::new();
    let sense = adc_config.enable_pin(peripherals.GPIO34, Attenuation::_11dB);
    let adc = Adc::new(peripherals.ADC1, adc_config);
    let cal = AdcCalLine::<ADC1>::new_cal(Attenuation::_11dB);

    // UART0 = on-board USB bridge, 115200 8N1 (the default frame format).
    let uart_config = UartConfig::default().with_baudrate(protocol::BAUD_RATE);
    let uart = match Uart::new(peripherals.UART0, uart_config) {
        Ok(uart) => uart.with_rx(peripherals.GPIO3).with_tx(peripherals.GPIO1),
        // A constant config fails the same way on every boot: report once and halt
        // (esp-backtrace) instead of reset-looping and flooding UART0 with boot logs.
        #[allow(
            clippy::panic,
            reason = "unrecoverable init error; esp-backtrace prints it and halts"
        )]
        Err(err) => panic!("UART0 init failed: {err:?}"),
    };

    let mac = esp_hal::efuse::base_mac_address();
    let mut mac_bytes = [0u8; 6];
    for (dst, src) in mac_bytes.iter_mut().zip(mac.as_bytes()) {
        *dst = *src;
    }
    // Constant prefix + 12 hex digits always fits; the `else` only guards future edits.
    #[allow(
        clippy::panic,
        reason = "unrecoverable init error; esp-backtrace prints it and halts"
    )]
    let Some(board_id) = BoardId::from_mac(BOARD_ID_PREFIX, &mac_bytes) else {
        panic!("board id prefix too long")
    };

    let board = EspBoard {
        mux_en,
        mux_a,
        mux_b,
        adc,
        sense,
        cal,
        button,
        delay: Delay::new(),
        adc_stuck: false,
    };
    let mut fixture = Fixture::new(board, EspSerial { uart }, board_id, FixtureConfig::DEFAULT);
    loop {
        fixture.poll();
    }
}
