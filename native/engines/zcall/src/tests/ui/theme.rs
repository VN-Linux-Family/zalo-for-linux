use super::*;

fn text(buffer: &[u8], len: usize) -> &str {
    std::str::from_utf8(&buffer[..len]).unwrap_or("")
}

#[test]
fn formats_call_timers_without_allocating() {
    let mut buffer = [0u8; 16];
    let len = format_elapsed(0, &mut buffer);
    assert_eq!(text(&buffer, len), "00:00");
    let len = format_elapsed(65_000, &mut buffer);
    assert_eq!(text(&buffer, len), "01:05");
    let len = format_elapsed(3_725_000, &mut buffer);
    assert_eq!(text(&buffer, len), "1:02:05");
}

#[test]
fn formats_network_rates_into_sixteen_bytes() {
    let mut buffer = [0u8; 16];
    let len = format_kbps(950, &mut buffer);
    assert_eq!(text(&buffer, len), "950 kbps");
    let len = format_kbps(12_300, &mut buffer);
    assert_eq!(text(&buffer, len), "12.3 Mbps");
}
