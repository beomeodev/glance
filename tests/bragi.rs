use glance::{
    bragi::{DecodeError, REPORT_LEN, Value, decode, request},
    properties::Property::{Firmware, Layout, ProductId},
};

fn synthetic(value: [u8; 4]) -> [u8; 1025] {
    let mut report = [0; 1025];
    report[2] = 2;
    report[4..8].copy_from_slice(&value);
    report
}

#[test]
fn only_wired_get_queries_with_empty_padding() {
    for (property, key) in [(ProductId, 0x12), (Firmware, 0x13), (Layout, 0x41)] {
        let report = request(property);
        assert_eq!(report.len(), 1025);
        assert_eq!(&report[..5], &[0, 8, 2, key, 0]);
        assert!(report[5..].iter().all(|&byte| byte == 0));
        assert_eq!(decode(property, &report), Err(DecodeError::Header));
    }
}

#[test]
fn preserve_numeric_properties_and_never_truncate_product_id() {
    assert_eq!(
        decode(ProductId, &synthetic([0x7c, 0x1b, 0, 0])),
        Ok(Value::ProductId(0x1b7c))
    );
    // Hand an actual mismatch to the state machine. Never project another PID
    // or truncate a wider value into the expected 1B7C.
    assert_eq!(
        decode(ProductId, &synthetic([0xc5, 0x1b, 0, 0])),
        Ok(Value::ProductId(0x1bc5))
    );
    assert_eq!(
        decode(ProductId, &synthetic([0x7c, 0x1b, 1, 0])),
        Err(DecodeError::ProductWidth)
    );
    assert_eq!(
        decode(Firmware, &synthetic([1, 2, 3, 4])),
        Ok(Value::Firmware(0x04030201))
    );
    assert_eq!(
        decode(Layout, &synthetic([0x21, 0, 0, 0])),
        Ok(Value::Layout(0x21))
    );
}

#[test]
fn reject_truncation_extra_bytes_and_unexpected_payload() {
    let mut report = synthetic([1, 2, 3, 4]).to_vec();
    for len in 0..REPORT_LEN {
        assert_eq!(decode(Firmware, &report[..len]), Err(DecodeError::Length));
    }
    report.push(0);
    assert_eq!(decode(Firmware, &report), Err(DecodeError::Length));
    report.pop();
    for index in [8, REPORT_LEN - 1] {
        report[index] = 1;
        assert_eq!(decode(Firmware, &report), Err(DecodeError::UnexpectedTail));
        report[index] = 0;
    }
}

#[test]
fn reject_every_nonmatching_header_and_device_error() {
    for byte in 0..=255 {
        for (offset, error) in [
            (0, DecodeError::ReportId),
            (1, DecodeError::Header),
            (2, DecodeError::Command),
            (3, DecodeError::Device(byte)),
        ] {
            let mut report = synthetic([0x7c, 0x1b, 0, 0]);
            if report[offset] != byte {
                report[offset] = byte;
                assert_eq!(decode(ProductId, &report), Err(error));
            }
        }
    }
}
