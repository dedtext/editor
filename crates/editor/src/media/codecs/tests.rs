use super::*;

/// The image as stored.
const STORED: ui::Orientation = ui::Orientation { mirrored: false, turns: 0 };

#[test]
fn an_orientation_turned_left_is_the_one_a_quarter_turn_less_to_the_right() {
    let left = STORED.turned(false);
    assert_eq!([1, 6, 3, 8].map(|o| oriented(o, left)), [8, 1, 6, 3]);
    assert_eq!([2, 7, 4, 5].map(|o| oriented(o, left)), [5, 2, 7, 4]);
    assert_eq!((oriented(6, left.turned(false)), oriented(0, left)), (8, 8));
}

#[test]
fn an_orientation_flipped_is_the_exif_orientation_that_image_reads_as_that_flip() {
    // EXIF orientation 2 mirrors left to right, 4 mirrors top to bottom, and 5 mirrors across the diagonal.
    assert_eq!((oriented(1, STORED.flipped(false)), oriented(1, STORED.flipped(true))), (2, 4));
    assert_eq!((oriented(2, STORED.flipped(false)), oriented(4, STORED.flipped(false))), (1, 3));
    assert_eq!(oriented(6, STORED.flipped(false)), 5);
    for exif in 1..=8 {
        assert_eq!(to_exif(from_exif(exif)), exif);
    }
}
