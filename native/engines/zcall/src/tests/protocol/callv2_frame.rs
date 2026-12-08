use super::*;

#[test]
fn encrypted_json_frame_roundtrips_across_socket_fragmentation() {
    let key = [0x42; 16];
    let value = serde_json::json!({"type":"request","data":{"text":"hello"}});
    let wire = format_outgoing_frames(&value, &key);
    let mut parser = FrameParser::new(key);
    let mut events = Vec::new();
    for bytes in wire.chunks(7) {
        events.extend(parser.push(bytes));
    }
    assert!(matches!(events.as_slice(), [FrameEvent::Json(decoded)] if decoded == &value));
}

#[test]
fn multiple_frames_in_one_read_stay_independent() {
    let key = [0x11; 16];
    let first = serde_json::json!({"type":"update","command":"callState"});
    let second = serde_json::json!({"type":"sendSignal","command":3});
    let mut wire = format_outgoing_frames(&first, &key);
    wire.extend_from_slice(&format_outgoing_frames(&second, &key));
    let mut parser = FrameParser::new(key);
    let events = parser.push(&wire);
    assert!(
        matches!(events.as_slice(), [FrameEvent::Json(a), FrameEvent::Json(b)] if a == &first && b == &second)
    );
}

#[test]
fn a_large_frame_is_one_dollar_segment_like_electron_expects() {
    let key = [0x24; 16];
    let value = serde_json::json!({"payload":"x".repeat(5000)});
    let wire = format_outgoing_frames(&value, &key);
    assert_eq!(
        wire.iter().filter(|byte| **byte == b'$').count(),
        1,
        "Electron decrypts each `$` segment directly; never split a message"
    );
    let mut parser = FrameParser::new(key);
    let events = parser.push(&wire);
    assert!(matches!(events.as_slice(), [FrameEvent::Json(decoded)] if decoded == &value));
}

#[test]
fn malformed_hex_is_rejected_without_panicking() {
    let mut parser = FrameParser::new([0x42; 16]);
    let events = parser.push(b"zz$");
    assert!(matches!(events.as_slice(), [FrameEvent::Error(_)]));
}

/// Electron wraps every outbound message in `buildListMsgs`: the hex is
/// sliced into 4000-character pieces and each piece carries
/// `#counter#total#index#` before the `$` terminator.
fn electron_build_list_msgs(hex: &str, counter: u64) -> Vec<u8> {
    let total = hex.len().div_ceil(4000);
    let mut wire = Vec::new();
    for index in 0..total {
        let end = (index * 4000 + 4000).min(hex.len());
        let piece = &hex[index * 4000..end];
        wire.extend_from_slice(format!("{piece}#{counter}#{total}#{index}#$").as_bytes());
    }
    wire
}

#[test]
fn chunked_electron_frame_is_reassembled_before_decrypting() {
    let key = [0x51; 16];
    let value =
        serde_json::json!({"type":"update","command":"init","data":{"blob":"y".repeat(6000)}});
    let wire = format_outgoing_frames(&value, &key);
    let hex = std::str::from_utf8(&wire[..wire.len() - 1]).unwrap();
    assert!(hex.len() > 4000, "fixture must span several chunks");
    let chunked = electron_build_list_msgs(hex, 77);
    assert!(chunked.iter().filter(|byte| **byte == b'$').count() > 1);

    let mut parser = FrameParser::new(key);
    let mut events = Vec::new();
    for bytes in chunked.chunks(11) {
        events.extend(parser.push(bytes));
    }
    assert!(matches!(events.as_slice(), [FrameEvent::Json(decoded)] if decoded == &value));
}

#[test]
fn chunk_pieces_are_assembled_by_index_not_arrival_order() {
    let key = [0x52; 16];
    let value =
        serde_json::json!({"type":"control","data":{"act":"request","blob":"z".repeat(5000)}});
    let wire = format_outgoing_frames(&value, &key);
    let hex = std::str::from_utf8(&wire[..wire.len() - 1]).unwrap();
    let total = hex.len().div_ceil(4000);
    assert!(total >= 3);
    let mut parser = FrameParser::new(key);
    let mut events = Vec::new();
    for index in (0..total).rev() {
        let end = (index * 4000 + 4000).min(hex.len());
        let piece = format!("{}#9#{total}#{index}#$", &hex[index * 4000..end]);
        events.extend(parser.push(piece.as_bytes()));
    }
    assert!(matches!(events.as_slice(), [FrameEvent::Json(decoded)] if decoded == &value));
}

#[test]
fn malformed_chunk_header_is_rejected_without_panicking() {
    let mut parser = FrameParser::new([0x53; 16]);
    let events = parser.push(b"abcd#1#2#9#$");
    assert!(matches!(events.as_slice(), [FrameEvent::Error(_)]));
    let events = parser.push(b"abcd#x#2#0#$");
    assert!(matches!(events.as_slice(), [FrameEvent::Error(_)]));
}
