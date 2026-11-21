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
use ict_core::protocol;

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

/// Board bring-up only: claims every peripheral in the AGENTS.md pinout and parks
/// the fixture in its safe state. Scan/protocol logic lives in `ict-core` (TODO).
#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[main]
fn main() -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    // Shared MUX_EN is active-LOW: drive it HIGH (both muxes off) before any S0..S3 change.
    let _mux_en = Output::new(peripherals.GPIO26, Level::High, OutputConfig::default());
    let _mux_a_sel = [
        Output::new(peripherals.GPIO16, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO17, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO18, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO19, Level::Low, OutputConfig::default()),
    ];
    let _mux_b_sel = [
        Output::new(peripherals.GPIO21, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO22, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO23, Level::Low, OutputConfig::default()),
        Output::new(peripherals.GPIO25, Level::Low, OutputConfig::default()),
    ];
    let _trigger = Input::new(
        peripherals.GPIO27,
        InputConfig::default().with_pull(Pull::Up),
    );

    // ADC1_CH6 on GPIO34. The pin stays uncalibrated so the raw code is visible for the
    // saturation rule; `cal` (eFuse two-point/Vref line fit) converts raw -> mV.
    let mut adc_config = AdcConfig::<ADC1>::new();
    let _sense = adc_config.enable_pin(peripherals.GPIO34, Attenuation::_11dB);
    let _adc = Adc::new(peripherals.ADC1, adc_config);
    let _cal = AdcCalLine::<ADC1>::new_cal(Attenuation::_11dB);

    // UART0 = on-board USB bridge. Nothing may be printed here except protocol replies.
    let uart_config = UartConfig::default().with_baudrate(protocol::BAUD_RATE);
    let _uart = match Uart::new(peripherals.UART0, uart_config) {
        Ok(uart) => uart.with_rx(peripherals.GPIO3).with_tx(peripherals.GPIO1),
        // A constant config fails the same way on every boot: report once and halt
        // (esp-backtrace) instead of reset-looping and flooding UART0 with boot logs.
        #[allow(
            clippy::panic,
            reason = "unrecoverable init error; esp-backtrace prints it and halts"
        )]
        Err(err) => panic!("UART0 init failed: {err:?}"),
    };

    let delay = Delay::new();
    loop {
        delay.delay_millis(1_000);
    }
}
