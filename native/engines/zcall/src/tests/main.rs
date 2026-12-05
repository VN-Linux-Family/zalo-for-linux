use super::load_callv2_key;
use std::fs;

#[test]
fn loads_zalo_call_v2_key_from_bundle_source() {
    let path = std::env::temp_dir().join(format!("zcall-main-key-{}.js", std::process::id()));
    fs::write(
        &path,
        format!(
            "prefix callV2TransportAesKey:\"{}\" suffix",
            "AQEBAQEBAQEBAQEBAQEBAQ=="
        ),
    )
    .unwrap();
    assert_eq!(load_callv2_key(&path).unwrap(), [1u8; 16]);
    fs::remove_file(path).unwrap();
}

#[test]
fn a_blocked_call_v2_frame_resumes_after_the_peer_drains() {
    use super::{write_pending_frame, PendingFrame, WriteOutcome};
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    let (mut writer, mut reader) = UnixStream::pair().expect("socket pair");
    writer.set_nonblocking(true).expect("nonblocking writer");
    let filler = vec![0x5au8; 64 * 1024];
    let mut filled = 0usize;
    loop {
        match writer.write(&filler) {
            Ok(0) => break,
            Ok(written) => filled += written,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) => panic!("socket fill failed: {error}"),
        }
    }
    assert!(filled > 0, "socket buffer did not fill");

    let payload = vec![0xa5u8; 512 * 1024];
    let expected = filled + payload.len();
    let drain = std::thread::spawn(move || {
        let mut total = 0usize;
        let mut buf = [0u8; 8192];
        while total < expected {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(read) => total += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => panic!("socket drain failed: {error}"),
            }
        }
        total
    });

    let mut frame = PendingFrame {
        bytes: payload,
        written: 0,
    };
    let outcome = loop {
        match write_pending_frame(&mut writer, &mut frame, None) {
            WriteOutcome::Blocked => {}
            other => break other,
        }
    };
    assert!(matches!(outcome, WriteOutcome::Complete));
    assert_eq!(frame.written, frame.bytes.len());
    assert_eq!(drain.join().expect("drain thread"), expected);
}
