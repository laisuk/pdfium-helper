use super::decoding::errors::ReadFrameHeaderError;
use super::{decompress, FrameDecoderError};

fn raw_frame(data: &[u8], checksum: bool) -> Vec<u8> {
    assert!(data.len() < 256);
    let mut frame = vec![
        0x28,
        0xb5,
        0x2f,
        0xfd,
        0x20 | if checksum { 4 } else { 0 },
        data.len() as u8,
    ];
    let block = ((data.len() as u32) << 3) | 1;
    frame.extend_from_slice(&block.to_le_bytes()[..3]);
    frame.extend_from_slice(data);
    if checksum {
        // Existing behavior: consume checksum bytes without validating them.
        frame.extend_from_slice(&[0; 4]);
    }
    frame
}

#[test]
fn frame_boundaries() {
    let first = raw_frame(b"first", false);
    let mut joined = first.clone();
    joined.extend_from_slice(&raw_frame(b"second", true));

    // The canonical entry point decodes a single Zstandard frame.
    assert_eq!(decompress(&joined).unwrap(), b"first");
    assert!(decompress(&[]).is_err());
    assert_eq!(decompress(&raw_frame(b"", false)).unwrap(), b"");

    // Last RLE block, regenerated size 100, repeated byte 9.
    let rle = [0x28, 0xb5, 0x2f, 0xfd, 0x20, 100, 0x23, 0x03, 0, 9];
    assert_eq!(decompress(&rle).unwrap(), vec![9; 100]);
}

#[test]
fn skippable_frames_keep_existing_entry_point_behavior() {
    let mut skip = 0x184d2a50u32.to_le_bytes().to_vec();
    skip.extend_from_slice(&3u32.to_le_bytes());
    skip.extend_from_slice(b"xyz");
    let mut input = skip.clone();
    input.extend_from_slice(&raw_frame(b"hello", false));
    input.extend_from_slice(&skip);

    assert!(matches!(
        decompress(&input),
        Err(FrameDecoderError::ReadFrameHeaderError(
            ReadFrameHeaderError::SkipFrame { .. }
        ))
    ));
}

#[test]
fn checksum_consumption_and_truncation() {
    let frame = raw_frame(b"checksum", true);
    assert_eq!(decompress(&frame).unwrap(), b"checksum");

    for end in 0..frame.len() {
        assert!(decompress(&frame[..end]).is_err());
    }
}

#[test]
fn dictionary_ids_and_window_limit() {
    let with_dictionary = [0x28, 0xb5, 0x2f, 0xfd, 0x21, 7, 0];
    assert!(matches!(
        decompress(&with_dictionary),
        Err(FrameDecoderError::DictNotProvided { dict_id: 7 })
    ));

    let max_window = [0x28, 0xb5, 0x2f, 0xfd, 0, 17 << 3, 9, 0, 0, b'x'];
    assert_eq!(decompress(&max_window).unwrap(), b"x");

    let large_window = [0x28, 0xb5, 0x2f, 0xfd, 0, (17 << 3) | 1];
    assert!(matches!(
        decompress(&large_window),
        Err(FrameDecoderError::WindowSizeTooBig {
            requested: 150_994_944,
            max: 134_217_728,
        })
    ));
}

#[test]
fn unknown_size_across_collection_boundaries() {
    const BLOCK_SIZE: usize = 128 * 1024;
    const LAST_BLOCK: u8 = 9;
    // No declared content size and an explicit 128 KiB window.
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 7 << 3];
    let mut expected = Vec::new();
    for value in 0..=LAST_BLOCK {
        let block = ((BLOCK_SIZE as u32) << 3) | u32::from(value == LAST_BLOCK);
        frame.extend_from_slice(&block.to_le_bytes()[..3]);
        frame.resize(frame.len() + BLOCK_SIZE, value);
        expected.resize(expected.len() + BLOCK_SIZE, value);
    }

    assert_eq!(decompress(&frame).unwrap(), expected);
}

#[test]
fn invalid_history_offsets_preserve_errors() {
    use super::decoding::{decode_buffer::DecodeBuffer, errors::DecodeBufferError};
    let mut buffer = DecodeBuffer::new(4);
    buffer.push(b"ab");
    assert!(matches!(
        buffer.repeat(3, 1),
        Err(DecodeBufferError::NotEnoughBytesInDictionary { got: 0, need: 1 })
    ));
    buffer.push(b"cde");
    assert!(matches!(
        buffer.repeat(6, 1),
        Err(DecodeBufferError::OffsetTooBig {
            offset: 6,
            buf_len: 5
        })
    ));
}

#[test]
fn collection_appends_wrapped_output_and_preserves_history() {
    use super::decoding::decode_buffer::DecodeBuffer;

    let mut buffer = DecodeBuffer::new(8);
    let initial: Vec<u8> = (0..24).collect();
    let mut output = b"prefix".to_vec();
    buffer.push(&initial);
    buffer.drain_into(&mut output, 16);
    assert_eq!(buffer.len(), 8);

    // Repeating the retained history wraps the ring's occupied region.
    buffer.repeat(8, 24).unwrap();
    buffer.drain_into(&mut output, 24);
    assert_eq!(buffer.len(), 8);
    buffer.repeat(8, 8).unwrap();
    buffer.drain_into(&mut output, 16);
    assert_eq!(buffer.len(), 0);

    let mut expected = b"prefix".to_vec();
    expected.extend_from_slice(&initial);
    expected.extend_from_slice(&initial[16..].repeat(4));
    assert_eq!(output, expected);

    buffer.drain_into(&mut output, 0);
    assert_eq!(output, expected);
}

#[test]
fn fcs_remains_a_capacity_hint() {
    for declared in [0, 2, 30] {
        let mut frame = raw_frame(b"actual output", true);
        frame[5] = declared;
        assert_eq!(decompress(&frame).unwrap(), b"actual output");
    }
}
