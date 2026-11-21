use ict_core::protocol;

#[test]
fn protocol_constants_match_desktop_contract() {
    assert_eq!(protocol::BAUD_RATE, 115_200);
    assert_eq!(protocol::HOST_TIMEOUT_MS, 4_500);
    assert_eq!(protocol::CHANNELS, 16);
    assert_eq!(protocol::PAIR_COUNT, 240);
    assert_eq!(protocol::MV_MAX, 3_300);
    assert_eq!(protocol::ADC_SATURATION_RAW, 4_085);
    assert_eq!(
        (protocol::CMD_PING, protocol::CMD_SCAN, protocol::RESP_PONG),
        ("PING", "SCAN", "PONG")
    );
}
