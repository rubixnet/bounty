//! Three tiny icons drawn in code (no image assets): a filled dot
//! (tracking), two bars (paused) and a ring (offline).

use crate::menu::IconState;

/// Icon edge in pixels.
pub const SIZE: u32 = 32;

/// RGBA pixels, `SIZE` x `SIZE`. `template` draws pure black with alpha only
/// (the macOS template image the OS recolours); otherwise a colour per state.
pub fn rgba(state: IconState, template: bool) -> Vec<u8> {
    let size = SIZE as i32;
    let centre = (size - 1) as f32 / 2.0;
    let mut out = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let colour: [u8; 3] = match (template, state) {
        (true, _) => [0, 0, 0],
        (false, IconState::Tracking) => [46, 160, 67],
        (false, IconState::Paused) => [227, 160, 8],
        (false, IconState::Offline) => [140, 140, 140],
    };
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 - centre, y as f32 - centre);
            let radius = (dx * dx + dy * dy).sqrt();
            let on = match state {
                IconState::Tracking => radius <= 11.0,
                IconState::Offline => (8.0..=11.5).contains(&radius),
                // Two vertical bars.
                IconState::Paused => {
                    (7..=13).contains(&x) && (7..=24).contains(&y)
                        || (18..=24).contains(&x) && (7..=24).contains(&y)
                }
            };
            out.extend_from_slice(&[colour[0], colour[1], colour[2], if on { 255 } else { 0 }]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [IconState; 3] = [IconState::Tracking, IconState::Paused, IconState::Offline];

    #[test]
    fn each_state_is_a_distinct_non_empty_image() {
        let images: Vec<_> = STATES.iter().map(|&s| rgba(s, false)).collect();
        for image in &images {
            assert_eq!(image.len(), (SIZE * SIZE * 4) as usize);
            assert!(image.chunks(4).any(|p| p[3] > 0), "something is drawn");
            assert!(image.chunks(4).any(|p| p[3] == 0), "not a solid square");
        }
        assert_ne!(images[0], images[1]);
        assert_ne!(images[1], images[2]);
        assert_ne!(images[0], images[2]);
    }

    #[test]
    fn the_template_image_is_black_with_alpha_only() {
        for state in STATES {
            let image = rgba(state, true);
            assert!(image.chunks(4).all(|p| p[..3] == [0, 0, 0]));
            assert!(image.chunks(4).any(|p| p[3] > 0));
        }
    }
}
