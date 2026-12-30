//! Candidate placement for embedded XIM clients. Some GTK clients send the
//! caret in widget units even though XIM expects pixels relative to the window.

use super::guard;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Point {
    x: i32,
    y: i32,
}

// https://specifications.freedesktop.org/xsettings/latest/
// The owner chooses its own byte order. Names and strings are padded to four
// bytes. Ignore the entire property if the owner sent a partial update.
fn window_scale(mut bytes: &[u8]) -> Option<i32> {
    let little = match bytes.first()? {
        0 => true,
        1 => false,
        _ => return None,
    };
    let word = |v: &mut &[u8]| -> Option<u32> {
        let (value, tail) = v.split_first_chunk::<4>()?;
        *v = tail;
        Some(if little { u32::from_le_bytes(*value) } else { u32::from_be_bytes(*value) })
    };
    bytes = bytes.get(8..)?;
    let count = word(&mut bytes)?;
    let mut scale = None;
    for _ in 0..count {
        let (&[kind, _, a, b], rest) = bytes.split_first_chunk::<4>()?;
        let len = if little { u16::from_le_bytes([a, b]) } else { u16::from_be_bytes([a, b]) };
        let name = rest.get(..usize::from(len))?;
        bytes = rest.get(usize::from(len).next_multiple_of(4)..)?;
        word(&mut bytes)?; // Last-change serial.
        if name == b"Gdk/WindowScalingFactor" {
            if kind != 0 || scale.is_some() {
                return None;
            }
            scale = Some(i32::try_from(word(&mut bytes)?).ok()?);
        } else {
            let size = match kind {
                0 => 4, // integer
                1 => (word(&mut bytes)? as usize).checked_next_multiple_of(4)?,
                2 => 8, // RGBA
                _ => return None,
            };
            bytes = bytes.get(size..)?;
        }
    }
    scale.filter(|&s| bytes.is_empty() && s > 0)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn kv_xim_scale(data: *const u8, size: usize) -> i32 {
    guard(1, || {
        if data.is_null() || size == 0 || size > 65536 {
            return 1;
        }
        // SAFETY: The caller holds the XCB property reply for this entire call.
        let bytes = unsafe { std::slice::from_raw_parts(data, size) };
        window_scale(bytes).unwrap_or(1)
    })
}

fn anchor(spot: Point, pointer: Point, extent: Point, scale: i32) -> Option<Point> {
    let inside = |p: Point| (0..extent.x).contains(&p.x) && (0..extent.y).contains(&p.y);
    if scale <= 1 || !inside(spot) || !inside(pointer) {
        return None;
    }
    let x = spot.x.checked_mul(scale)?;
    // One line of text with room for padding and the baseline, in widget units.
    let line = 32i32.checked_mul(scale)?;
    // A click may be well to the right of the caret in a wide search box.
    // Require a large displacement, at least twice the horizontal agreement,
    // and a pointer on the same line. Never place the popup at the pointer.
    let distance = (x - pointer.x).abs();
    if x >= extent.x
        || x - spot.x < line
        || distance > extent.x / 4
        || distance > (spot.x - pointer.x).abs() / 2
    {
        return None;
    }
    // A client can already include a vertical offset from its embedded view.
    // Only change that axis if the original line is clearly wrong as well.
    let y = if (spot.y - pointer.y).abs() <= line {
        spot.y
    } else {
        let y = spot.y.checked_mul(scale)?;
        if y >= extent.y || (y - pointer.y).abs() > line {
            return None;
        }
        y
    };
    Some(Point { x, y })
}

#[unsafe(no_mangle)]
extern "C" fn kv_xim_anchor(spot: Point, pointer: Point, extent: Point, scale: i32) -> Point {
    guard(spot, || anchor(spot, pointer, extent, scale).unwrap_or(spot))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(little: bool, scale: u32) -> Vec<u8> {
        let word = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
        let mut data = vec![u8::from(!little), 0, 0, 0];
        data.extend(word(1));
        data.extend(word(4));
        for (kind, name, value) in [
            (1, "Example/String", [word(3), *b"abc\0"].concat()),
            (0, "Gdk/WindowScalingFactor", word(scale).to_vec()),
            (2, "Example/Rgba", vec![0; 8]),
            (0, "Xft/DPI", word(98304).to_vec()),
        ] {
            let n = name.len() as u16;
            data.extend([kind, 0]);
            data.extend(if little { n.to_le_bytes() } else { n.to_be_bytes() });
            data.extend(name.as_bytes());
            data.resize(data.len().next_multiple_of(4), 0);
            data.extend(word(1));
            data.extend(value);
        }
        data
    }

    #[test]
    fn settings_allow_other_keys_and_either_byte_order() {
        for little in [true, false] {
            let data = property(little, 3);
            assert_eq!(window_scale(&data), Some(3));
            for end in 0..data.len() {
                assert_eq!(window_scale(&data[..end]), None);
            }
            assert_eq!(window_scale(&property(little, 0)), None);
            assert_eq!(window_scale(&property(little, u32::MAX)), None);
        }
    }

    #[test]
    fn malformed_settings_do_not_change_placement() {
        let mut data = property(true, 2);
        data[0] = 2;
        assert_eq!(window_scale(&data), None);
        data[0] = 0;
        data[12] = 9;
        assert_eq!(window_scale(&data), None);
        data[12] = 1;
        data[36..40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(window_scale(&data), None);
        let mut data = property(true, 2);
        data[8..12].copy_from_slice(&8u32.to_le_bytes());
        data.extend_from_within(12..);
        assert_eq!(window_scale(&data), None);
    }

    const fn p(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    #[test]
    fn scale_only_the_axes_supported_by_the_line_and_pointer() {
        for scale in [2, 3, 4] {
            let size = p(600 * scale, 260 * scale);
            let pointer = p(420 * scale, 171 * scale);
            let expected = p(409 * scale, 183 * scale);
            assert_eq!(kv_xim_anchor(p(409, 183), pointer, size, scale), expected);
            assert_eq!(kv_xim_anchor(p(409, expected.y), pointer, size, scale), expected);
            assert_eq!(kv_xim_anchor(expected, pointer, size, scale), expected);
        }
    }

    #[test]
    fn wide_search_field_preserves_the_reported_row() {
        let size = p(3600, 2000);
        let raw = p(905, 215);
        for pointer in [p(1820, 208), p(2140, 235), p(2550, 240)] {
            assert_eq!(kv_xim_anchor(raw, pointer, size, 2), p(1810, 215));
        }
    }

    #[test]
    fn no_guess_with_uncertain_pointer_or_invalid_geometry() {
        let raw = p(409, 183);
        let size = p(1200, 520);
        for pointer in [p(410, 160), p(650, 160), p(810, 20), p(820, 280), p(1180, 180), p(-3, 10)] {
            assert_eq!(kv_xim_anchor(raw, pointer, size, 2), raw);
        }
        for scale in [-1, 0, 1, 3, i32::MAX] {
            assert_eq!(kv_xim_anchor(raw, p(840, 350), size, scale), raw);
        }
        for spot in [p(0, 0), p(12, 170), p(-1, 120), p(850, 170), p(400, 999)] {
            assert_eq!(kv_xim_anchor(spot, p(840, 350), size, 2), spot);
        }
    }
}
