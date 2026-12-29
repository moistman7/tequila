use super::foretell::build_target_view;
use super::*;
use crate::render::testgpu::{Gpu, committed};

/// So many degrees every picture is turned to the right, whatever the mouse does (0: as it does), for whoever tries the window with it.
pub(in super::super) static TO_THE_RIGHT: AtomicU32 = AtomicU32::new(0);

pub(super) fn told(view: &View) -> Option<Target> {
    let right = f64::from(TO_THE_RIGHT.load(Relaxed)).to_radians();
    (right != 0.0).then(|| Target { view: orbit_view(view, right, 0.0, 0.0), deep: false, before: 0 })
}

pub(in super::super) fn test_view(pos: [f64; 3], yaw_right: f64, pitch_up: f64) -> View {
    let base = View {
        to_world: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, -1.0, 0.0, 0.0], [pos[0], pos[1], pos[2], 1.0]],
        from_world: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, -1.0, 0.0], [0.0, 1.0, 0.0, 0.0], [-pos[0], -pos[2], pos[1], 1.0]],
        to_clip: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.777_777_8, 0.0, 0.0], [0.0, 0.0, 0.0001, -1.0], [0.0, 0.0, 0.1, 0.0]],
        from_clip: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.5625, 0.0, 0.0], [0.0, 0.0, 0.0, 10.0], [0.0, 0.0, -1.0, 0.001]],
        near: 0.1,
        far: 1000.0,
        fov: 1.0,
        aspect: 16.0 / 9.0,
    };
    if yaw_right == 0.0 && pitch_up == 0.0 { base } else { build_target_view(&base, yaw_right, pitch_up) }
}

#[test]
fn only_the_known_library_is_used() {
    let mut file = vec![7; 13];
    for word in [0xfeef_04bd_u32, 0x0001_0000, 310 << 16 | 4, 0] {
        file.extend(word.to_le_bytes());
    }
    assert_eq!(version(&file), Some([310, 4, 0, 0]));
    assert!(known(version(&file)).is_ok());
    assert_eq!(version(&file[..file.len() - 1]), None);
    assert!(known(Some([311, 0, 0, 0])).unwrap_err().contains("311.0.0.0"));
    assert!(known(None).is_err());
}

#[test]
fn another_word_than_ngx_asks_for_our_own() {
    for (said, nvidia) in [(None, false), (Some(""), false), (Some(" NGX "), true), (Some("native"), false), (Some("own"), false)] {
        assert_eq!(nvidia_said(said), nvidia, "{said:?}");
    }
}

#[test]
fn the_panel_reports_the_same_switch_as_generated_frames_use() {
    let was = ASKED.swap(true, Relaxed);
    let with_fg = stands().unwrap().with_fg;
    ASKED.store(was, Relaxed);
    assert_eq!(with_fg, tuning().generated);
    assert!(!yes(Some("0"), true));
    assert!(yes(None, true));
}

#[test]
fn the_mirrored_edge_is_96_unless_said_otherwise() {
    for (said, is) in [(None, 96), (Some("bad"), 96), (Some("-8"), 96), (Some(" 0 "), 0), (Some("7"), 0), (Some("99"), 96), (Some("1024"), 256)] {
        assert_eq!(edge(said), is, "{said:?}");
    }
}

#[test]
fn a_wider_picture_has_a_wider_camera() {
    let format = DXGI_FORMAT_R10G10B10A2_UNORM;
    let layout = Layout::new([2560, 1440], format, [1280, 720], 96).unwrap();
    assert_eq!((layout.whole(), layout.whole_depth(), layout.depth_edge), ([2752, 1632], [1376, 816], [48, 48]));
    // What was at the picture's right edge is as far from the middle as before, in pixels.
    let view = test_view([0.0; 3], 0.0, 0.0);
    let wide = layout.camera(&view);
    let at = |v: &View, width: f64| v.to_clip[0][0] * width / 2.0;
    assert!((at(&view, 2560.0) - at(&wide, 2752.0)).abs() < 1e-9);
    assert!((wide.to_clip[1][1] * wide.from_clip[1][1] - 1.0).abs() < 1e-6);
    assert_eq!(Layout::new([64, 64], format, [32, 32], 96), None, "smaller than its edge");
    assert_eq!(Layout::new([64, 64], format, [0, 32], 0), None);
}

/// Where a place of the picture (0 to 1) is seen by another camera at the same point, from their axes alone.
fn seen_by(from: &View, to: &View, [u, v]: [f64; 2]) -> [f64; 2] {
    let (x, y) = ((u * 2.0 - 1.0) / from.to_clip[0][0], (1.0 - v * 2.0) / from.to_clip[1][1]);
    let ray = [0, 1, 2].map(|i| x * from.to_world[0][i] + y * from.to_world[1][i] - from.to_world[2][i]);
    let dot = |axis: usize| (0..3).map(|i| ray[i] * to.to_world[axis][i]).sum::<f64>();
    let w = -dot(2);
    [0.5 + 0.5 * dot(0) * to.to_clip[0][0] / w, 0.5 - 0.5 * dot(1) * to.to_clip[1][1] / w]
}

const AT: [f64; 3] = [4200.0, -3000.0, 23.0];

#[test]
fn only_a_turn_about_the_eye_has_a_field() {
    let view = test_view(AT, 0.0, 0.0);
    let said = |to: &View| field_words(&view, to, [33, 19]);
    assert_eq!(said(&view).unwrap()[32..], [33, 19, 1]);
    assert_eq!(said(&test_view(AT, 0.02, 0.01)).unwrap()[34], 0);
    let mut moved = view;
    moved.to_world[3][0] += 0.001;
    assert!(said(&moved).is_none());
    let mut zoomed = view;
    zoomed.to_clip[0][0] *= 1.1;
    assert!(said(&zoomed).is_none());
    assert!(said(&test_view(AT, 1.5, 0.0)).is_none(), "a corner is behind the camera");
}

fn half(bits: u16) -> f64 {
    let (sign, exponent, rest) = (if bits >> 15 == 1 { -1.0 } else { 1.0 }, i32::from(bits >> 10 & 31), f64::from(bits & 1023));
    sign * if exponent == 0 { rest * 2f64.powi(-24) } else { (1.0 + rest / 1024.0) * 2f64.powi(exponent - 15) }
}

#[test]
fn the_field_says_where_everything_went() {
    let Some(gpu) = Gpu::get() else { return };
    let (view, to) = (test_view(AT, 0.0, 0.0), test_view(AT, 0.019, 0.011));
    let mut warp = Warp::default();
    let mut field = None;
    gpu.run(|l| field = Some(warp.said(&gpu.device, l, [65, 37], &view, &to).unwrap()));
    let field = field.unwrap();
    assert_eq!(field.size, [33, 19]);
    const PITCH: u32 = 512;
    let buffer = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, u64::from(PITCH) * 19, D3D12_RESOURCE_FLAG_NONE);
    let read = || {
        gpu.copy_rows(&field.texture, &buffer, DXGI_FORMAT_R16G16B16A16_FLOAT, field.size, PITCH, false);
        gpu.read_buffer(&buffer, 0, u64::from(PITCH) * 19)
    };
    let bytes = read();
    for (x, y) in [(0, 0), (16, 9), (32, 18), (31, 1)] {
        let at = (y * PITCH + x * 8) as usize;
        let got: [f64; 4] = std::array::from_fn(|i| half(u16::from_le_bytes([bytes[at + 2 * i], bytes[at + 2 * i + 1]])));
        let uv = [(f64::from(x) + 0.5) / 33.0, (f64::from(y) + 0.5) / 19.0];
        let (from, into) = (seen_by(&to, &view, uv), seen_by(&view, &to, uv));
        let want = [from[0] - uv[0], from[1] - uv[1], into[0] - uv[0], into[1] - uv[1]];
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 2e-5), "{x},{y}: {got:?} for {want:?}");
    }
    gpu.run(|l| drop(warp.said(&gpu.device, l, [65, 37], &view, &view).unwrap()));
    let rows = read();
    assert!(rows.chunks(PITCH as usize).all(|row| row[..33 * 8].iter().all(|&b| b == 0)), "nothing turned");
    let field_rows = |rows: &[u8]| rows.chunks(PITCH as usize).flat_map(|row| row[..33 * 8].to_vec()).collect::<Vec<_>>();
    // After some of them no pass is recorded for another: what a test puts there stays.
    for _ in 0..4 {
        gpu.run(|l| drop(warp.said(&gpu.device, l, [65, 37], &view, &view).unwrap()));
    }
    let marked = vec![0x11; (PITCH * 19) as usize];
    gpu.write_buffer(&buffer, 0, &marked);
    gpu.copy_rows(&field.texture, &buffer, DXGI_FORMAT_R16G16B16A16_FLOAT, field.size, PITCH, true);
    gpu.run(|l| drop(warp.said(&gpu.device, l, [65, 37], &view, &view).unwrap()));
    assert_eq!(field_rows(&read()), field_rows(&marked), "no pass for nothing");
    // A turn is said again, and so is that it is over.
    gpu.run(|l| drop(warp.said(&gpu.device, l, [65, 37], &view, &to).unwrap()));
    assert_eq!(field_rows(&read()), field_rows(&bytes));
    gpu.run(|l| drop(warp.said(&gpu.device, l, [65, 37], &view, &view).unwrap()));
    assert!(field_rows(&read()).iter().all(|&b| b == 0), "nothing turned any more");
}

/// The library turns a picture as far as it was told, and the strip that comes into view is not black. Only with `TEQUILA_LATEWARP=1` and
/// `LARP_DLSS_PATH` naming a folder that has it (the driver's part stays for the whole process, which has not been seen to
/// end by itself after this test: the library waits for something as Windows takes it out).
#[test]
fn the_library_turns_a_picture() {
    if std::env::var("TEQUILA_LATEWARP").as_deref() != Ok("1") {
        return;
    }
    let Some(gpu) = Gpu::get() else { return };
    dlss::install(&gpu.device);
    assert!(dlss::there(), "no DLSS here");
    library().unwrap();
    const SIZE: [u32; 2] = [1280, 720];
    const PITCH: u32 = 1280 * 4;
    let format = DXGI_FORMAT_R10G10B10A2_UNORM;
    let texture = |size, format| generate::texture(&gpu.device, &generate::plain(size, format, D3D12_RESOURCE_FLAG_NONE)).unwrap();
    let buffer = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, u64::from(PITCH) * 720, D3D12_RESOURCE_FLAG_NONE);
    let filled = |t: &ID3D12Resource, format, size: [u32; 2], value: &dyn Fn(u32, u32) -> u32| {
        let rows: Vec<u8> = (0..size[1]).flat_map(|y| (0..PITCH / 4).map(move |x| (x, y))).flat_map(|(x, y)| value(x, y).to_le_bytes()).collect();
        gpu.write_buffer(&buffer, 0, &rows);
        gpu.copy_rows(t, &buffer, format, size, PITCH, true);
    };
    // Red grows to the right, green downwards.
    let (picture, into) = (texture(SIZE, format), texture(SIZE, format));
    filled(&picture, format, SIZE, &|x, y| (100 + x / 2) | (100 + y) << 10 | 3 << 30);
    let copies = Arc::new(generate::Copies::for_tests(texture([640, 360], DXGI_FORMAT_R32_FLOAT), texture([640, 360], DXGI_FORMAT_R16G16_FLOAT)));
    filled(&copies.depth, DXGI_FORMAT_R32_FLOAT, [640, 360], &|_, _| 0.01f32.to_bits());
    let view = test_view(AT, 0.0, 0.0);
    let inputs = Inputs { copies, said: generate::tests::SAID_SMALL, moves: true, view: Some(view), consumed: ConsumedInput::default() };
    let mut warp = Warp::default();
    let turn = 1f64.to_radians();
    for edge in [96, 0] {
        let mut keeps = Keeps::new();
        let mut said = Ok(());
        let from = Picture { texture: &picture, size: SIZE, format };
        gpu.run(|l| said = warp.recorded(&gpu.device, l, from, edge, &inputs, &view, &test_view(AT, turn, 0.0), &into, &mut keeps));
        said.unwrap();
        gpu.copy_rows(&into, &buffer, format, SIZE, PITCH, false);
        let bytes = gpu.read_buffer(&buffer, 0, u64::from(PITCH) * 720);
        let at = |x: usize, y: usize| {
            let p = (y * 1280 + x) * 4;
            let v = u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap());
            [v & 1023, v >> 10 & 1023]
        };
        // Turned to the right by 1 degree: 11 pixels further to the left.
        let [red, green] = at(640, 360);
        println!("edge {edge}: the middle is {red},{green}, the right edge {:?}", at(1278, 360));
        assert!((424..=427).contains(&red) && (458..=462).contains(&green), "{red},{green}");
        if edge > 0 {
            assert!(at(1278, 360)[0] > 700, "{:?}", at(1278, 360));
        }
    }
    let said = gpu.complaints();
    assert!(said.is_empty(), "{}", said.join(" | "));
}
