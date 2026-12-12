//! The size a PNG, JPEG or WebP file declares, read from its container without decoding.
//!
//! An image loader allocates from the sizes a file declares, so a picture from the network is
//! measured here before it is saved or handed to the loader.
//!
//! Invariants:
//! - A size is returned only for a whole file: a PNG that reaches `IEND` after image data, a JPEG
//!   that ends with its end marker, a WebP whose chunks fill the file exactly.
//! - Every picture inside a WebP declares the size its container gives it, so none can ask the
//!   loader for more than the size returned. An animated WebP has no size here: these pictures
//!   are stills, and its frames are a path into the decoder that is not needed.
//! - Nothing here allocates or decodes. Whether the compressed data decodes is the loader's to
//!   say; a caller shows something else when it does not.

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn le16(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?)))
}

fn le24(bytes: &[u8], at: usize) -> Option<u32> {
    Some(le16(bytes, at)? | u32::from(*bytes.get(at.checked_add(2)?)?) << 16)
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The size `(width, height)` a whole PNG, JPEG or WebP file declares. `None` for anything else:
/// another kind of file, a page a proxy sent in place of the picture, a file cut short, or a WebP
/// with a picture of another size than its container says, or an animated WebP.
pub fn picture_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(PNG) {
        return png_size(bytes);
    }
    if bytes.starts_with(b"RIFF") {
        return webp_size(bytes);
    }
    // A JPEG's frame header is the one size it has; a whole file ends with the end-of-image marker.
    let (width, height) = crate::details::jpeg_dimensions(bytes)?;
    bytes.ends_with(&[0xFF, 0xD9]).then_some((u32::from(width), u32::from(height)))
}

/// A PNG's size: its chunks are walked from `IHDR`, which must come first and once, to `IEND`,
/// with image data between them.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = PNG.len();
    let mut size = None;
    let mut data = false;
    loop {
        let len = usize::try_from(be32(bytes, at)?).ok()?;
        let body_at = at.checked_add(8)?;
        let kind = bytes.get(at.checked_add(4)?..body_at)?;
        // The chunk's checksum follows its body, and both must be in the file.
        at = body_at.checked_add(len)?.checked_add(4)?;
        let body = bytes.get(body_at..at)?;
        match kind {
            b"IHDR" if size.is_none() && len == 13 => size = Some((be32(body, 0)?, be32(body, 4)?)),
            b"IHDR" => return None,
            _ if size.is_none() => return None,
            b"IDAT" => data = true,
            b"IEND" => return size.filter(|_| data),
            _ => {}
        }
    }
}

/// Calls `visit` with the name and the data of each RIFF chunk in `body`, in order. `None` when a
/// chunk or the byte of padding after it runs past the end of `body`, or when `visit` says so.
fn each_chunk<'a>(mut body: &'a [u8], mut visit: impl FnMut(&'a [u8], &'a [u8]) -> Option<()>) -> Option<()> {
    while !body.is_empty() {
        let len = usize::try_from(le32(body, 4)?).ok()?;
        let end = len.checked_add(8)?;
        visit(body.get(..4)?, body.get(8..end)?)?;
        // A chunk of odd length is followed by one byte of padding, which must be there too.
        body = body.get(end.checked_add(len % 2)?..)?;
    }
    Some(())
}

/// The size the `VP8 ` (lossy) or `VP8L` (lossless) bitstream in `data` declares. `None` for
/// another chunk, and for a bitstream whose header the decoder refuses.
fn bitstream_size(kind: &[u8], data: &[u8]) -> Option<(u32, u32)> {
    match kind {
        // A key frame: the frame tag, the start code, then 14 bits for each side.
        b"VP8 " if data.first()? & 1 == 0 && data.get(3..6)? == [0x9D, 0x01, 0x2A] => Some((le16(data, 6)? & 0x3FFF, le16(data, 8)? & 0x3FFF)),
        b"VP8L" if data.first() == Some(&0x2F) => {
            let bits = le32(data, 1)?;
            Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
        }
        _ => None,
    }
}

/// A WebP's size. A plain file is one bitstream and has its size. An extended file (`VP8X`) names
/// a canvas, and its pictures follow as chunks with headers of their own: each must be the
/// canvas's size, because the decoder allocates for a bitstream from the bitstream's own header
/// before it compares the two. A file that says it is animated, or holds any part of an
/// animation, has no size.
fn webp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    // The file ends where the RIFF header says: the decoder reads a little past that point, so
    // nothing may follow that this walk does not see.
    if bytes.get(8..12)? != b"WEBP" || usize::try_from(le32(bytes, 4)?).ok()?.checked_add(8)? != bytes.len() {
        return None;
    }
    let mut chunks = 0usize;
    let mut plain = false;
    let mut canvas = None;
    let mut pictures = false;
    each_chunk(bytes.get(12..)?, |kind, data| {
        chunks += 1;
        if chunks == 1 && kind == b"VP8X" {
            // Bit 1 of the flags says the file is animated.
            if data.first()? & 0x02 != 0 {
                return None;
            }
            canvas = Some((le24(data, 4)? + 1, le24(data, 7)? + 1));
            return Some(());
        }
        if chunks == 1 {
            canvas = Some(bitstream_size(kind, data)?);
            (plain, pictures) = (true, true);
        }
        if plain {
            // The decoder reads only the first chunk of a plain file.
            return Some(());
        }
        let (width, height) = canvas?;
        match kind {
            b"VP8 " | b"VP8L" => {
                if bitstream_size(kind, data)? != (width, height) {
                    return None;
                }
                pictures = true;
            }
            // The decoder looks inside an animation frame whatever the flags say.
            b"ANIM" | b"ANMF" => return None,
            _ => {}
        }
        Some(())
    })?;
    canvas.filter(|_| pictures)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A whole 2 by 2 PNG, made for this test with Pillow.
    const PNG_2X2: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x02\x08\x02\0\0\0\xfd\xd4\x9as\0\0\0\x16IDATx\xdac<a#\xc7\xc0\xc0\xc0\xc4\xc0\xc0\xc0\xc0\xc0\0\0\x0el\x01&>\x8f\xedG\0\0\0\0IEND\xaeB`\x82";
    /// The lossless bitstream of a 2 by 2 WebP, made for this test with Pillow.
    const VP8L_2X2: &[u8] = b"/\x01@\0\0\x07P\x9e\x22\xd7\xa3\xff\x81\x88\xe8\x7f\0";

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut chunk = kind.to_vec();
        chunk.extend_from_slice(&(data.len() as u32).to_le_bytes());
        chunk.extend_from_slice(data);
        chunk.resize(chunk.len() + data.len() % 2, 0);
        chunk
    }

    fn webp(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = chunks.concat();
        [b"RIFF", &(body.len() as u32 + 4).to_le_bytes()[..], b"WEBP", &body].concat()
    }

    /// An extended header for a canvas of `width` by `height`.
    fn vp8x(width: u32, height: u32) -> Vec<u8> {
        let mut data = vec![0; 4];
        data.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
        data.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        chunk(b"VP8X", &data)
    }

    /// The header of a lossy key frame of `width` by `height`, with no picture data after it.
    fn vp8(width: u16, height: u16) -> Vec<u8> {
        let mut data = vec![0, 0, 0, 0x9D, 0x01, 0x2A];
        data.extend_from_slice(&width.to_le_bytes());
        data.extend_from_slice(&height.to_le_bytes());
        chunk(b"VP8 ", &data)
    }

    /// An animation frame of `width` by `height` at the canvas's corner, holding `inside`.
    fn anmf(width: u32, height: u32, inside: &[u8]) -> Vec<u8> {
        let mut data = vec![0; 6];
        data.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
        data.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        data.extend_from_slice(&[0; 4]);
        data.extend_from_slice(inside);
        chunk(b"ANMF", &data)
    }

    #[test]
    fn a_whole_picture_has_the_size_it_declares() {
        assert_eq!(picture_size(PNG_2X2), Some((2, 2)));
        assert_eq!(picture_size(&webp(&[chunk(b"VP8L", VP8L_2X2)])), Some((2, 2)));
        assert_eq!(picture_size(&webp(&[vp8(640, 480)])), Some((640, 480)));
        let extended = webp(&[vp8x(2, 2), chunk(b"ICCP", b"profile"), chunk(b"VP8L", VP8L_2X2)]);
        assert_eq!(picture_size(&extended), Some((2, 2)), "a frame of the canvas's size");
        let jpeg = [&[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x40, 0x00, 0x80][..], &[0; 12], &[0xFF, 0xD9]].concat();
        assert_eq!(picture_size(&jpeg), Some((128, 64)));
    }

    #[test]
    fn a_picture_cut_short_has_no_size() {
        let whole = [
            PNG_2X2.to_vec(),
            webp(&[chunk(b"VP8L", VP8L_2X2)]),
            webp(&[vp8x(2, 2), chunk(b"VP8L", VP8L_2X2)]),
            [&[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x40, 0x00, 0x80][..], &[0; 12], &[0xFF, 0xD9]].concat(),
        ];
        for picture in whole {
            assert!(picture_size(&picture).is_some());
            for kept in [picture.len() - 1, picture.len() / 2, 30, 24, 0] {
                assert_eq!(picture_size(&picture[..kept.min(picture.len() - 1)]), None, "{kept} of {} bytes", picture.len());
            }
        }
        // The headers alone, which name a size but hold no picture.
        assert_eq!(picture_size(&PNG_2X2[..33]), None);
        assert_eq!(picture_size(&webp(&[vp8x(128, 128)])), None, "a canvas with nothing on it");
        let no_data = [&PNG_2X2[..33], &PNG_2X2[PNG_2X2.len() - 12..]].concat();
        assert_eq!(picture_size(&no_data), None, "a PNG with no image data");
    }

    #[test]
    fn a_webp_chunk_of_odd_length_without_its_padding_has_no_size() {
        // The bitstream is 17 bytes long, so a byte of padding follows it.
        let padded = webp(&[vp8x(2, 2), chunk(b"VP8L", VP8L_2X2)]);
        assert_eq!(picture_size(&padded), Some((2, 2)));
        let mut bare = padded[..padded.len() - 1].to_vec();
        let len = bare.len() as u32 - 8;
        bare[4..8].copy_from_slice(&len.to_le_bytes());
        assert_eq!(picture_size(&bare), None, "the file ends with the chunk's last byte");
        let mut plain = webp(&[chunk(b"VP8L", VP8L_2X2)]);
        plain.pop();
        let len = plain.len() as u32 - 8;
        plain[4..8].copy_from_slice(&len.to_le_bytes());
        assert_eq!(picture_size(&plain), None, "a plain file is held to the same rule");
    }

    /// These pictures are stills. A file that is animated by its flag, or holds any part of an
    /// animation whatever its flag says, is refused before the decoder sees it.
    #[test]
    fn an_animated_webp_has_no_size() {
        let still = webp(&[vp8x(128, 128), vp8(128, 128)]);
        assert_eq!(picture_size(&still), Some((128, 128)));
        let mut flagged = still.clone();
        flagged[20] |= 0x02;
        assert_eq!(picture_size(&flagged), None, "the animation flag");
        let frame = anmf(64, 32, &vp8(64, 32));
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), frame.clone()])), None, "a frame of an animation, inside the canvas");
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), vp8(128, 128), frame])), None, "a frame of an animation beside a still");
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), chunk(b"ANIM", &[0; 6]), vp8(128, 128)])), None, "the animation's settings alone");
    }

    /// The decoder allocates for a frame from the frame's own header, so a small canvas must not
    /// carry a larger frame past the check.
    #[test]
    fn a_webp_frame_of_another_size_than_its_canvas_has_no_size() {
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), vp8(8192, 8192)])), None, "a huge lossy frame");
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), chunk(b"VP8L", VP8L_2X2)])), None, "a lossless frame of another size");
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), vp8(128, 128), vp8(8192, 8192)])), None, "a second frame");
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), anmf(64, 64, &vp8(8192, 8192))])), None, "a huge frame in an animation");
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), anmf(8192, 8192, &vp8(8192, 8192))])), None, "an animation frame outside the canvas");
        let mut trailing = webp(&[vp8x(128, 128), vp8(128, 128)]);
        trailing.extend_from_slice(&vp8(8192, 8192));
        assert_eq!(picture_size(&trailing), None, "a frame after the end of the file's RIFF data");
        assert_eq!(picture_size(&webp(&[vp8x(128, 128), vp8(128, 128)])), Some((128, 128)));
    }
}
