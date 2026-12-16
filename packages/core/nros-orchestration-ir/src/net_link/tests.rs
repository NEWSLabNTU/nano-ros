use super::*;

const LO: &str = "bandwidth_bps = 1000\nmtu = 1500\nl2_overhead = 38\n";

#[test]
fn a_bare_table_parses_with_everything_else_unstated() {
    let t = parse_net_table(LO).unwrap();
    assert_eq!(t.wire_bytes(1500), 1538);
    assert_eq!(t.byte_rate(), 125, "1000 bit/s is 125 byte/s");
    assert_eq!(
        parse_net_table("bandwidth_bps = 1007\nmtu = 1\nl2_overhead = 0\n")
            .unwrap()
            .byte_rate(),
        125,
        "rounded down"
    );
    assert!(t.latency.is_none());
    assert!(
        t.background.is_none(),
        "absent background is unbounded, not none"
    );
    assert_eq!(t.evidence_of("bandwidth_bps"), Evidence::Declared);
}

#[test]
fn a_measured_claim_states_its_basis() {
    let e = parse_net_table(&format!("{LO}evidence = {{ mtu = \"measured\" }}\n")).unwrap_err();
    assert!(e.contains("basis"), "{e}");
    let t = parse_net_table(&format!(
        "{LO}evidence = {{ mtu = \"measured\" }}\nbasis = \"ip link\"\n"
    ))
    .unwrap();
    assert_eq!(t.evidence_of("mtu"), Evidence::Measured);
}

#[test]
fn evidence_names_only_claims() {
    let e = parse_net_table(&format!("{LO}evidence = {{ speed = \"declared\" }}\n")).unwrap_err();
    assert!(e.contains("\"speed\""), "{e}");
}

#[test]
fn nonsense_is_refused() {
    for bps in [0, 1, 7] {
        let e = parse_net_table(&format!(
            "bandwidth_bps = {bps}\nmtu = 1500\nl2_overhead = 0\n"
        ))
        .unwrap_err();
        assert!(e.contains("below 8 bit/s"), "{bps}: {e}");
    }
    assert_eq!(
        parse_net_table("bandwidth_bps = 8\nmtu = 1\nl2_overhead = 0\n")
            .unwrap()
            .byte_rate(),
        1
    );
    assert!(parse_net_table("bandwidth_bps = 1\nmtu = 0\nl2_overhead = 0\n").is_err());
    let e = parse_net_table(&format!("{LO}latency = {{ min_us = 5, max_us = 1 }}\n")).unwrap_err();
    assert!(e.contains("latency"), "{e}");
    assert!(parse_net_table(&format!("{LO}speed = 1\n")).is_err());
}

/// The Linux host board's own table parses, and its measured rate says how
/// it was measured.
#[test]
fn the_linux_host_states_its_loopback() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../boards/nros-board-linux/nros-net.toml"
    );
    let text = std::fs::read_to_string(path).unwrap();
    let all = parse_net_tables(&text).unwrap();
    let lo = &all["lo"];
    assert_eq!(lo.l2_overhead, 0);
    assert!(
        lo.background.is_none(),
        "the board cannot know what else uses lo: a deployment states it"
    );
    assert_eq!(lo.evidence_of("bandwidth_bps"), Evidence::Measured);
    assert!(
        lo.basis
            .as_deref()
            .is_some_and(|b| b.contains("not a guarantee") || b.contains("iperf"))
    );
}

// GitHub #6861: a short frame is padded up to the interface's minimum, and
// the gap between two frames rounds down, so the frame rate errs high.
#[test]
fn a_short_frame_is_padded_and_its_gap_rounds_down() {
    let eth = parse_net_table(
        "bandwidth_bps = 100_000_000\nmtu = 1500\nl2_overhead = 38\nmin_frame_bytes = 84\n",
    )
    .unwrap();
    assert_eq!(eth.wire_bytes(41), 84, "padded");
    assert_eq!(eth.wire_bytes(1500), 1538);
    // 84 B at 12.5 MB/s is 6.72 µs.
    assert_eq!(eth.min_frame_gap_us(41), 6);
    // Unstated padding is none: a frame never looks longer than it is.
    let bare = parse_net_table(LO).unwrap();
    assert_eq!(bare.wire_bytes(1), 39);
    // Never 0: a loopback's tiny gap still counts one release a microsecond.
    let lo =
        parse_net_table("bandwidth_bps = 80_000_000_000\nmtu = 65536\nl2_overhead = 0\n").unwrap();
    assert_eq!(lo.min_frame_gap_us(1), 1);
    // A rate that is not a multiple of 8 bits: the gap is over the stated
    // bit rate, never the rounded-down byte rate. 100 wire bytes at
    // 115_201 bit/s are 6944.38 µs, so 6944; over 14_400 byte/s it would be
    // 6944.44, the same here, but at 9 bit/s one byte is 888_888 µs, where
    // the 1 byte/s it rounds to would give 1_000_000.
    let uart = parse_net_table("bandwidth_bps = 115_201\nmtu = 1500\nl2_overhead = 0\n").unwrap();
    assert_eq!(uart.min_frame_gap_us(100), 6944);
    let slow = parse_net_table("bandwidth_bps = 9\nmtu = 1\nl2_overhead = 0\n").unwrap();
    assert_eq!(slow.min_frame_gap_us(1), 888_888);
}
