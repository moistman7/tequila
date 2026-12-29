//! PlayStation prompts in place of the title's Xbox button pictures, drawn
//! into the shapes each icon already has (the hook can redraw an icon's
//! shapes, not add any).
//!
//! The pictures were drawn by Kole, the triangle by AeroWeak; [`art`] holds their
//! outlines. A shape is one colour, so an icon is drawn in layers: a black
//! silhouette at the back, then its white face with the symbol or lettering
//! cut out of it, so that the black shows through. The direction pad's arrows
//! not pressed are a grey layer of their own. The icon's shapes left over are
//! drawn empty. An icon the title animates, or one with fewer shapes than the
//! picture has layers, keeps the title's picture.

use larp_core::pad::PadControl;
use larp_formats::gfx::{self, Contour, Edge, Point, ShapeBody};

use super::{CELL_TWIPS, Icons, Refusal, controls, read_icons};

mod art;

pub(super) const BLACK: [u8; 4] = [0, 0, 0, 0xFF];
pub(super) const WHITE: [u8; 4] = [0xFF; 4];
/// The direction pad's arrows that are not pressed.
pub(super) const GREY: [u8; 4] = [0x68, 0x68, 0x68, 0xFF];

/// One colour of a picture and what it fills.
pub(super) type Layer = ([u8; 4], Vec<Contour>);

/// The outlines of a path in [`art`]'s notation; `None` when it is not one.
pub(super) fn outlines(path: &str) -> Option<Vec<Contour>> {
    path.split_terminator('Z')
        .map(|outline| {
            let mut contour: Option<Contour> = None;
            // Each letter starts a piece of the outline.
            let starts: Vec<usize> = outline
                .match_indices(|c: char| c.is_ascii_uppercase())
                .map(|(at, _)| at)
                .collect();
            let ends = starts.iter().skip(1).copied().chain([outline.len()]);
            for (&start, end) in starts.iter().zip(ends) {
                let numbers = outline[start + 1..end]
                    .split_ascii_whitespace()
                    .map(|number| number.parse().ok())
                    .collect::<Option<Vec<i32>>>()?;
                let edge = match (&outline[start..=start], numbers.as_slice()) {
                    ("M", &[x, y]) if contour.is_none() => {
                        contour = Some(Contour { start: Point { x, y }, edges: Vec::new() });
                        continue;
                    }
                    ("L", &[x, y]) => Edge::Line(Point { x, y }),
                    ("Q", &[cx, cy, x, y]) => Edge::Curve {
                        control: Point { x: cx, y: cy },
                        to: Point { x, y },
                    },
                    _ => return None,
                };
                contour.as_mut()?.edges.push(edge);
            }
            contour
        })
        .collect()
}

/// A layer of `paths` in one colour.
pub(super) fn layer(rgba: [u8; 4], paths: &[&str]) -> Option<Layer> {
    let outlines = paths.iter().map(|path| outlines(path)).collect::<Option<Vec<_>>>()?;
    Some((rgba, outlines.concat()))
}

/// The disc of a button or a stick, `cut` out of its face.
fn disc(cut: &[&str]) -> Option<Vec<Layer>> {
    let face = [&[art::DISC], cut].concat();
    Some(vec![layer(BLACK, &[art::DISC_EDGE])?, layer(WHITE, &face)?])
}

/// A cap in a silhouette of its own, `label` cut out of its face.
fn cap(edge: &str, face: &str, label: &str) -> Option<Vec<Layer>> {
    Some(vec![layer(BLACK, &[edge])?, layer(WHITE, &[face, label])?])
}

/// The upper arrow at `path` turned to `direction` about the cell's middle.
fn arrow(path: &str, direction: PadControl) -> Option<Vec<Contour>> {
    let turn = |Point { x, y }: Point| match direction {
        PadControl::Right => Point { x: CELL_TWIPS - y, y: x },
        PadControl::Down => Point { x: CELL_TWIPS - x, y: CELL_TWIPS - y },
        PadControl::Left => Point { x: y, y: CELL_TWIPS - x },
        _ => Point { x, y },
    };
    Some(outlines(path)?.iter().map(|outline| outline.map(turn)).collect())
}

/// The direction pad, its `pressed` arrows white and the others grey.
fn direction_pad(pressed: &[PadControl]) -> Option<Vec<Layer>> {
    use PadControl as C;
    let arrows = |path, wanted: &dyn Fn(&C) -> bool| {
        [C::Up, C::Right, C::Down, C::Left]
            .into_iter()
            .filter(|direction| wanted(direction))
            .map(|direction| arrow(path, direction))
            .collect::<Option<Vec<_>>>()
            .map(|arrows| arrows.concat())
    };
    let mut layers = vec![
        (BLACK, arrows(art::ARROW_EDGE, &|_| true)?),
        (GREY, arrows(art::ARROW, &|direction| !pressed.contains(direction))?),
        (WHITE, arrows(art::ARROW, &|direction| pressed.contains(direction))?),
    ];
    layers.retain(|(_, outlines)| !outlines.is_empty());
    Some(layers)
}

/// The picture of an icon by its number (`super::ICONS`), back to front.
fn picture(number: u32) -> Option<Vec<Layer>> {
    use art::{
        CIRCLE, CROSS, L3, LEFT, R3, RIGHT, SQUARE, TILT_DOWN, TILT_LEFT, TILT_RIGHT, TILT_UP,
        TRIANGLE, TURN_BACK, TURN_CLOCKWISE,
    };
    match number {
        4..=7 | 10 | 11 => direction_pad(controls(number)?),
        // The whole pad, once with no arrow pressed and once with them all.
        8 => direction_pad(&[]),
        9 => direction_pad(controls(number)?),
        12 => disc(&[LEFT, TILT_UP]),
        13 => disc(&[LEFT, TILT_DOWN]),
        14 => disc(&[LEFT, TILT_LEFT]),
        15 => disc(&[LEFT, TILT_RIGHT]),
        16 => disc(&[L3]),
        17 => disc(&[LEFT]),
        18 => disc(&[LEFT, TILT_UP, TILT_DOWN]),
        19 => disc(&[LEFT, TILT_LEFT, TILT_RIGHT]),
        20 => disc(&[LEFT, TURN_CLOCKWISE]),
        21 => disc(&[RIGHT, TILT_UP]),
        22 => disc(&[RIGHT, TILT_DOWN]),
        23 => disc(&[RIGHT, TILT_LEFT]),
        24 => disc(&[RIGHT, TILT_RIGHT]),
        25 => disc(&[R3]),
        26 => disc(&[RIGHT]),
        27 => disc(&[RIGHT, TILT_UP, TILT_DOWN]),
        28 => disc(&[RIGHT, TILT_LEFT, TILT_RIGHT]),
        29 => disc(&[RIGHT, TURN_CLOCKWISE]),
        30 => disc(&[CROSS]),
        31 => disc(&[CIRCLE]),
        32 => disc(&[SQUARE]),
        33 => disc(&[TRIANGLE]),
        34 => cap(art::BUMPER_EDGE, art::BUMPER, art::L1),
        35 => cap(art::TRIGGER_EDGE, art::TRIGGER, art::L2),
        36 => cap(art::BUMPER_EDGE, art::BUMPER, art::R1),
        37 => cap(art::TRIGGER_EDGE, art::TRIGGER, art::R2),
        38 => Some(vec![
            layer(BLACK, &[art::OPTIONS_PILL_EDGE])?,
            layer(BLACK, &[art::OPTIONS_LINES_EDGE])?,
            layer(WHITE, &[art::OPTIONS])?,
        ]),
        39 => cap(art::TOUCHPAD_EDGE, art::TOUCHPAD, ""),
        58 => disc(&[LEFT, TURN_BACK]),
        59 => disc(&[RIGHT, TURN_BACK]),
        _ => None,
    }
}

/// The new bodies of an icon's shapes, back to front, those past the
/// picture's layers empty; `None` when the icon has too few for it.
fn redrawn(number: u32, shapes: &[u16]) -> Option<Vec<ShapeBody>> {
    drawn_as(&picture(number)?, shapes)
}

/// `layers` as the bodies of an icon's `shapes`, both back to front; the shapes
/// past the layers are empty. `None` when there are too few.
pub(super) fn drawn_as(layers: &[Layer], shapes: &[u16]) -> Option<Vec<ShapeBody>> {
    let empty = (BLACK, Vec::new());
    (layers.len() <= shapes.len()).then_some(())?;
    shapes
        .iter()
        .zip(layers.iter().chain(std::iter::repeat(&empty)))
        .map(|(&shape, (rgba, outlines))| gfx::shape(shape, *rgba, outlines))
        .collect()
}

/// `movie` with PlayStation pictures in the known icons.
#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only the Windows hook draws the symbols")
)]
pub(crate) fn playstation(movie: &[u8]) -> Result<Vec<u8>, Refusal> {
    let Icons { movie, icons } = read_icons(movie)?;
    let bodies: Vec<ShapeBody> = icons
        .iter()
        .filter_map(|(number, shapes)| {
            let bodies = redrawn(*number, shapes);
            // An icon that keeps the title's picture is found from here. `tracing` is a
            // Windows-only dependency of this crate, so the log is too.
            #[cfg(windows)]
            tracing::info!(
                icon = number,
                shapes = shapes.len(),
                drawn = bodies.is_some(),
                "prompts: PlayStation icon"
            );
            bodies
        })
        .flatten()
        .collect();
    if bodies.is_empty() {
        return Err(Refusal::NothingDrawn);
    }
    movie.replace_shapes(&bodies).ok_or(Refusal::Unreadable)
}

#[cfg(test)]
pub(crate) mod tests {
    use larp_core::pad::PadControl;
    use larp_formats::gfx::{self, Contour, Edge, Movie, Point, ShapeLook};

    use super::super::fixtures::{icon_movie, known_icons};
    use super::super::{ICONS, Refusal, controls};
    use super::{BLACK, GREY, WHITE, outlines, picture, playstation, redrawn};

    const LETTERS: [u8; 4] = [10, 20, 30, 0xFF];

    /// A shape of one rectangle in one colour.
    fn solid(id: u16, rgba: [u8; 4], [left, top, right, bottom]: [i32; 4]) -> gfx::ShapeBody {
        let point = |x, y| Point { x, y };
        let rectangle = Contour {
            start: point(left, top),
            edges: [
                point(right, top),
                point(right, bottom),
                point(left, bottom),
                point(left, top),
            ]
            .map(Edge::Line)
            .to_vec(),
        };
        gfx::shape(id, rgba, &[rectangle]).unwrap()
    }

    /// The icon number that pictures `wanted` alone.
    fn number_of(wanted: PadControl) -> u32 {
        known_icons()
            .into_iter()
            .find(|&(number, _)| controls(number) == Some(&[wanted][..]))
            .unwrap()
            .0
    }

    fn is_trigger(number: u32) -> bool {
        matches!(
            controls(number),
            Some([PadControl::LeftTrigger | PadControl::RightTrigger])
        )
    }

    /// The fixture icons drawn like the title's: a frame filling the
    /// 1280-twip cell, a shape, then the letter. A trigger's last two shapes
    /// are its two letters, the left one first.
    pub(crate) fn title_like() -> Vec<u8> {
        let fixture = icon_movie(&known_icons());
        let movie = Movie::parse(&fixture).unwrap();
        let bodies: Vec<_> = known_icons()
            .into_iter()
            .flat_map(|(number, shapes)| {
                let (next, front) = if is_trigger(number) {
                    ([300, 320, 600, 960], [680, 320, 980, 960])
                } else {
                    ([200, 200, 1080, 1080], [440, 320, 840, 960])
                };
                [
                    solid(shapes[0], WHITE, [0, 0, 1280, 1280]),
                    solid(shapes[1], LETTERS, next),
                    solid(shapes[2], LETTERS, front),
                ]
            })
            .collect();
        movie.replace_shapes(&bodies).unwrap()
    }

    fn look(movie: &[u8], id: u16) -> Option<ShapeLook> {
        Movie::parse(movie).unwrap().shape_look(id)
    }

    /// The points an outline runs through, its curves in eight steps.
    fn through(outline: &Contour) -> Vec<[f64; 2]> {
        let place = |p: Point| [f64::from(p.x), f64::from(p.y)];
        let mut points = vec![place(outline.start)];
        for edge in &outline.edges {
            let from = *points.last().unwrap();
            let [control, to] = edge.points().map(place);
            points.extend((1..=8).map(|step| {
                let t = f64::from(step) / 8.0;
                [0, 1].map(|axis| {
                    let near = from[axis] + (control[axis] - from[axis]) * t;
                    let far = control[axis] + (to[axis] - control[axis]) * t;
                    near + (far - near) * t
                })
            }));
        }
        points
    }

    /// How many times a layer's outlines go clockwise round a point: 1 is
    /// filled and 0 is not; any other is outlines on top of each other.
    pub(in super::super) fn turns(layer: &[Contour], [x, y]: [f64; 2]) -> i32 {
        layer
            .iter()
            .map(|outline| {
                through(outline)
                    .windows(2)
                    .map(|pair| {
                        let [[ax, ay], [bx, by]] = [pair[0], pair[1]];
                        let left = (bx - ax) * (y - ay) - (x - ax) * (by - ay);
                        match (ay <= y, by <= y) {
                            (true, false) if left > 0.0 => 1,
                            (false, true) if left < 0.0 => -1,
                            _ => 0,
                        }
                    })
                    .sum::<i32>()
            })
            .sum()
    }

    /// The colour an icon shows at a point of its cell.
    fn colour(number: u32, x: f64, y: f64) -> Option<[u8; 4]> {
        picture(number)
            .unwrap()
            .iter()
            .rev()
            .find(|(_, outlines)| turns(outlines, [x, y]) != 0)
            .map(|(rgba, _)| *rgba)
    }

    #[test]
    fn every_known_icon_has_a_picture() {
        let original = title_like();

        let drawn = playstation(&original).unwrap();

        for &(number, _) in ICONS {
            assert!(picture(number).is_some(), "icon {number}");
        }
        for (number, shapes) in known_icons() {
            let layers = picture(number).unwrap();
            for (index, &shape) in shapes.iter().enumerate() {
                let after = look(&drawn, shape).unwrap();
                assert_ne!(Some(after), look(&original, shape), "icon {number}");
                match layers.get(index) {
                    Some((rgba, _)) => assert_eq!(after.rgba, Some(*rgba), "icon {number}"),
                    // A shape left over shows nothing of the title's picture.
                    None => assert_eq!((after.low, after.high), (Point { x: 0, y: 0 }, Point { x: 0, y: 0 })),
                }
            }
        }
        assert!(picture(3).is_none());
    }

    #[test]
    fn every_layer_is_closed_in_the_cell_and_fills_each_point_once() {
        for &(number, _) in ICONS {
            for (rgba, outlines) in picture(number).unwrap() {
                assert!(gfx::shape(1, rgba, &outlines).is_some(), "icon {number}");
                for point in outlines.iter().flat_map(Contour::points) {
                    assert!((0..=1280).contains(&point.x), "icon {number}");
                    assert!((0..=1280).contains(&point.y), "icon {number}");
                }
                for x in (7..1280).step_by(33) {
                    for y in (7..1280).step_by(33) {
                        let turns = turns(&outlines, [f64::from(x), f64::from(y)]);
                        assert!((0..=1).contains(&turns), "icon {number} at {x} {y}: {turns}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_buttons_symbol_is_cut_out_of_its_white_disc() {
        use PadControl as C;
        // The black edge, the white face, and nothing outside the disc.
        for button in [C::A, C::B, C::X, C::Y] {
            let number = number_of(button);
            assert_eq!(colour(number, 640.0, 50.0), Some(BLACK), "{button:?}");
            assert_eq!(colour(number, 640.0, 150.0), Some(WHITE), "{button:?}");
            assert_eq!(colour(number, 60.0, 60.0), None, "{button:?}");
        }
        // The cross is black in the middle, the others are open there.
        let middles = [C::A, C::B, C::X, C::Y].map(|button| colour(number_of(button), 640.0, 640.0));
        assert_eq!(middles, [Some(BLACK), Some(WHITE), Some(WHITE), Some(WHITE)]);
        // The left of the circle and of the square, and the triangle's base.
        assert_eq!(colour(number_of(C::B), 305.0, 640.0), Some(BLACK));
        assert_eq!(colour(number_of(C::X), 360.0, 640.0), Some(BLACK));
        assert_eq!(colour(number_of(C::Y), 640.0, 900.0), Some(BLACK));
        assert_eq!(colour(number_of(C::Y), 640.0, 1000.0), Some(WHITE));
    }

    #[test]
    fn the_direction_pads_pressed_arrows_are_white() {
        let arrows = |number| {
            [(640.0, 200.0), (1080.0, 640.0), (640.0, 1080.0), (200.0, 640.0)]
                .map(|(x, y)| colour(number, x, y).unwrap())
        };
        // Up, right, down, left.
        assert_eq!(arrows(4), [WHITE, GREY, GREY, GREY]);
        assert_eq!(arrows(5), [GREY, GREY, WHITE, GREY]);
        assert_eq!(arrows(6), [GREY, GREY, GREY, WHITE]);
        assert_eq!(arrows(7), [GREY, WHITE, GREY, GREY]);
        assert_eq!(arrows(8), [GREY; 4]);
        assert_eq!(arrows(9), [WHITE; 4]);
        assert_eq!(arrows(10), [WHITE, GREY, WHITE, GREY]);
        assert_eq!(arrows(11), [GREY, WHITE, GREY, WHITE]);
        // The title draws the whole pad in two shapes.
        assert_eq!([8, 9].map(|number| picture(number).unwrap().len()), [2, 2]);
    }

    #[test]
    fn a_sticks_arrowheads_point_the_way_it_tilts() {
        // Where the arrowheads up, right, down and left of the letter are.
        let heads = |number| {
            [(640.0, 250.0), (1030.0, 640.0), (640.0, 1030.0), (250.0, 640.0)]
                .map(|(x, y)| colour(number, x, y) == Some(BLACK))
        };
        for (left, right, expected) in [
            (12, 21, [true, false, false, false]),
            (13, 22, [false, false, true, false]),
            (14, 23, [false, false, false, true]),
            (15, 24, [false, true, false, false]),
            (17, 26, [false; 4]),
            (18, 27, [true, false, true, false]),
            (19, 28, [false, true, false, true]),
        ] {
            assert_eq!(heads(left), expected, "icon {left}");
            assert_eq!(heads(right), expected, "icon {right}");
        }
        // A stick turned clockwise has its arrow's head on the left.
        for (number, head, open) in [(20, 238.0, 400.0), (58, 1042.0, 880.0)] {
            assert_eq!(colour(number, head, 600.0), Some(BLACK), "icon {number}");
            assert_eq!(colour(number, open, 380.0), Some(WHITE), "icon {number}");
        }
    }

    #[test]
    fn an_icon_with_too_few_shapes_keeps_its_picture() {
        // Up alone is three colours, a button two.
        assert!(redrawn(4, &[1, 2]).is_none());
        assert!(redrawn(4, &[1, 2, 3]).is_some());
        assert!(redrawn(30, &[1]).is_none());
        assert_eq!(redrawn(30, &[1, 2, 3, 4, 5]).unwrap().len(), 5);
    }

    #[test]
    fn a_path_that_is_not_one_is_refused() {
        assert!(outlines("M0 0L10 0L0 10L0 0Z").is_some());
        assert_eq!(outlines("").unwrap().len(), 0);
        for path in ["L10 0Z", "M0 0L10Z", "M0 0C1 1 2 2 3 3Z", "M0 0Lx 1Z", "M0 0M1 1Z", "Z"] {
            assert!(outlines(path).is_none(), "{path}");
        }
    }

    #[test]
    fn a_movie_that_is_not_the_icon_movie_is_refused() {
        assert_eq!(playstation(b"GFX"), Err(Refusal::NotIconMovie));
        // 19 known icons, the face buttons among them: some other movie.
        let mut icons = known_icons();
        icons.retain(|&(number, _)| number >= 21);
        icons.truncate(19);
        assert_eq!(playstation(&icon_movie(&icons)), Err(Refusal::NotIconMovie));
    }
}
