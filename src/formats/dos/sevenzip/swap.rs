// Swap2 and Swap4: docs/7z/codecs.md, section 8.

use super::in_place::in_place;
use super::stream::{Boxed, Stream};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Width {
    Two,
    Four,
}

pub(super) fn swap(stream: Boxed<'_>, width: Width) -> impl Stream + '_ {
    // Bytes at the end that are no group stay as they are.
    in_place(stream, move |data| swap_groups(data, width))
}

// Its own inverse. Returns the size of the groups.
pub(super) fn swap_groups(data: &mut [u8], width: Width) -> usize {
    match width {
        Width::Two => {
            data.chunks_exact_mut(2).for_each(|group| group.swap(0, 1));
            data.len() - data.len() % 2
        }
        Width::Four => {
            data.chunks_exact_mut(4).for_each(<[u8]>::reverse);
            data.len() - data.len() % 4
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::input::testing::{drain, failing, hex, pieces};
    use super::*;

    // 11.4
    #[test]
    fn vectors() {
        for cut in 1..10 {
            let two = pieces(&hex("62 61 61 63 63 62 62 61 63"), cut);
            assert_eq!(drain(swap(two, Width::Two)), (b"abcabcabc".to_vec(), None));
            let four = pieces(&hex("61 63 62 61 62 61 63 62 63"), cut);
            assert_eq!(
                drain(swap(four, Width::Four)),
                (b"abcabcabc".to_vec(), None)
            );
        }
        assert_eq!(drain(swap(pieces(&[], 1), Width::Four)), (vec![], None));
    }

    #[test]
    fn tails() {
        for len in 0..13usize {
            let data: Vec<u8> = (0..len as u8).collect();
            for cut in 1..6 {
                for (width, size) in [(Width::Two, 2), (Width::Four, 4)] {
                    let mut want = data.clone();
                    want.chunks_exact_mut(size).for_each(<[u8]>::reverse);
                    assert_eq!(drain(swap(pieces(&data, cut), width)), (want, None));
                }
            }
        }
    }

    #[test]
    fn error_comes_after_the_data() {
        let (out, error) = drain(swap(failing(&[1, 2, 3, 4, 5, 6], 5), Width::Four));
        assert_eq!(out, [4, 3, 2, 1, 5, 6]);
        assert!(error.unwrap().contains("the stage before"));
    }
}
