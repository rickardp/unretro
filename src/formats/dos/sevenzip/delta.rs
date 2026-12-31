// The Delta filter: docs/7z/codecs.md, section 7.

use super::in_place::in_place;
use super::stream::{Boxed, Stream};
use crate::formats::common::delta::Delta;

pub(super) fn delta(stream: Boxed<'_>, distance: usize) -> impl Stream + '_ {
    let mut filter = Delta::new(distance);
    in_place(stream, move |data| {
        filter.undo(data);
        data.len()
    })
}

#[cfg(test)]
mod tests {
    use super::super::input::testing::{drain, failing, hex, noise, pieces};
    use super::*;

    // 11.4
    #[test]
    fn vectors() {
        for (distance, data) in [
            (1, "61 01 01 fe 01 01 fe 01 01"),
            (4, "61 62 63 61 01 01 fe 01 01"),
            (256, "61 62 63 61 62 63 61 62 63"),
        ] {
            for cut in 1..10 {
                let stream = delta(pieces(&hex(data), cut), distance);
                assert_eq!(drain(stream), (b"abcabcabc".to_vec(), None));
            }
        }
    }

    #[test]
    fn pieces_of_any_size() {
        let want = noise(3, 5000);
        for distance in [1, 2, 7, 255, 256] {
            let mut data = want.clone();
            for i in (distance..data.len()).rev() {
                data[i] = data[i].wrapping_sub(data[i - distance]);
            }
            for cut in [1, 3, 255, 256, 257, 4999, 5000] {
                let stream = delta(pieces(&data, cut), distance);
                assert_eq!(drain(stream), (want.clone(), None), "{distance} {cut}");
            }
        }
    }

    #[test]
    fn error_comes_after_the_data() {
        let (out, error) = drain(delta(failing(&[1, 1, 1], 2), 1));
        assert_eq!(out, [1, 2, 3]);
        assert!(error.unwrap().contains("the stage before"));
    }
}
