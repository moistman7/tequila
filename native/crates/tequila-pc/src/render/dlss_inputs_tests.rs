//! Broken numbers and texels, the masks, and the plain picture, on the card.
use super::super::testgpu::{Gpu, committed};
use super::super::textures::Textures;
use super::*;

const SIZE: [u32; 2] = [32, 16];
const PITCH: u32 = 256;

#[test]
fn keeping_nr_on_with_low_headroom_requires_an_explicit_request() {
    assert!(!nr_force(None));
    assert!(["", "0", "auto", "no", "off", "false", "unknown"].into_iter().all(|s| !nr_force(Some(s))));
    assert!(["1", " ON ", "true", "Yes"].into_iter().all(|s| nr_force(Some(s))));
}

#[test]
fn numbers_that_are_none_become_harmless_ones() {
    let bad = Numbers { jitter: [f32::NAN, 0.25], vectors_scale: [0.0, f32::INFINITY], milliseconds: -1.0, before_exposure: f32::NAN };
    assert_eq!(bad.sound(), Numbers { jitter: [0.0, 0.25], vectors_scale: [1.0, 1.0], milliseconds: 16.667, before_exposure: 1.0 });
    let good = Numbers { jitter: [-0.5, 0.25], vectors_scale: [-1.0, 2.0], milliseconds: 0.0, before_exposure: 0.25 };
    assert_eq!(good.sound(), good);
    assert_eq!(Numbers { before_exposure: f32::from_bits(1), ..good }.sound().before_exposure, 1.0);
    assert_eq!(Numbers { before_exposure: 4.0, ..good }.sound().before_exposure, 4.0);
}

#[test]
fn a_missing_exposure_or_invalid_mask_cannot_be_bound_as_a_guide() {
    let Some(gpu) = Gpu::get() else { return };
    let all = Textures::new(&gpu.device).unwrap();
    let scalar = all.of(1, &[3, 0, 0, 0, 1, 0, 1, 1 | 1 << 16, 41, 1, 0, 0, 5, 0]).unwrap();
    let mask = made(&all, 2, 61);
    assert!(exposure(&scalar) && !exposure(&mask));
    assert!(mask_format(&scalar, SIZE).is_none());
    assert!(mask_format(&mask, [0, 1]).is_none());
    assert!(mask_format(&mask, [SIZE[0] + 1, SIZE[1]]).is_none());
    assert_eq!(mask_format(&mask, SIZE), Some(DXGI_FORMAT_R8_UNORM));
}

#[test]
fn whose_mask_counts_goes_by_the_variable() {
    let of = |value| {
        let masks = Masks::of(value);
        (masks.wants(), masks.by_brightness())
    };
    assert_eq!(["", "auto", " OFF ", "title", "fallback"].map(of), [([true; 2], true), ([true; 2], true), ([false; 2], false), ([true, false], false), ([false; 2], true)]);
    assert!([None, Some(""), Some("1")].into_iter().all(unless_off) && !["0", " Off", "false", "no"].into_iter().any(|v| unless_off(Some(v))));
}

fn made(all: &Textures, object: usize, format: u32) -> Arc<Tex> {
    all.of(object, &[3, 0, 0, 0, SIZE[0], 0, SIZE[1], 1 | 1 << 16, format, 1, 0, 0, 5, 0]).unwrap()
}

fn fill<const N: usize>(gpu: &Gpu, tex: &ID3D12Resource, format: DXGI_FORMAT, texel: impl Fn(u32, u32) -> [u8; N]) {
    let mut rows = vec![0u8; (PITCH * SIZE[1]) as usize];
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            let at = (y * PITCH) as usize + x as usize * N;
            rows[at..at + N].copy_from_slice(&texel(x, y));
        }
    }
    let buffer = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, rows.len() as u64, D3D12_RESOURCE_FLAG_NONE);
    gpu.write_buffer(&buffer, 0, &rows);
    gpu.copy_rows(tex, &buffer, format, SIZE, PITCH, true);
}

fn read(gpu: &Gpu, tex: &ID3D12Resource, format: DXGI_FORMAT) -> Vec<u8> {
    let buffer = committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, (PITCH * SIZE[1]).into(), D3D12_RESOURCE_FLAG_NONE);
    gpu.copy_rows(tex, &buffer, format, SIZE, PITCH, false);
    gpu.read_buffer(&buffer, 0, (PITCH * SIZE[1]).into())
}

const ONE: u16 = 0x3c00;
const TWO: u16 = 0x4000;
const NONE: u16 = 0x7e00;
const ENDLESS: u16 = 0x7c00;

#[test]
fn rr_mirror_guides_bound_reflectance_and_ignore_nonfinite_mask_weights() {
    use super::super::passes::turn_batch;
    let Some(gpu) = Gpu::get() else { return };
    let device = &gpu.device;
    let rgba = DXGI_FORMAT_R16G16B16A16_FLOAT;
    let white = texture(device, SIZE, rgba).unwrap();
    fill(&gpu, &white, rgba, |_, _| four([ONE; 4]));
    let weight = |values: [u16; 4]| {
        let t = texture(device, SIZE, DXGI_FORMAT_R16_FLOAT).unwrap();
        fill(&gpu, &t, DXGI_FORMAT_R16_FLOAT, |x, _| values[x as usize % 4].to_le_bytes());
        t
    };
    let light = weight([ENDLESS, NONE, 0x3800, 0]);
    let glass = weight([0, ENDLESS, 0, ONE]);
    let mut reads = [None; 14];
    reads[..4].fill(Some((&white, rgba)));
    reads[7] = Some((&light, DXGI_FORMAT_R16_FLOAT));
    reads[8] = Some((&glass, DXGI_FORMAT_R16_FLOAT));
    let formats = [rgba, rgba, rgba, DXGI_FORMAT_R16_FLOAT, DXGI_FORMAT_R8_UNORM];
    let out = formats.map(|f| texture(device, SIZE, f).unwrap());
    let writes = [0, 1, 2, 3, 4].map(|i| (&out[i], formats[i]));
    let mut constants = [0; 40];
    constants[..3].copy_from_slice(&[SIZE[0], SIZE[1], 1.0f32.to_bits()]);
    constants[15] = 2 | 16 | 32 | 128; // mask, light, transparency, packed roughness
    let nothing = committed(device, D3D12_HEAP_TYPE_DEFAULT, 256, D3D12_RESOURCE_FLAG_NONE);
    let mut pass = Pass::with_buffers(device, include_bytes!("../../shaders/guides.dxil"), 40, 14, 5, 2).unwrap();
    gpu.run(|list| {
        turn_batch(list, &out.each_ref().map(|t| (t, Is::Home, Is::Written)));
        pass.run_with(device, &Batch::new(list), &constants, &reads, &writes, &[unsafe { nothing.GetGPUVirtualAddress() }; 2], SIZE.map(|s| s.div_ceil(8)));
        turn_batch(list, &out.each_ref().map(|t| (t, Is::Written, Is::Home)));
    });
    let specular = read(&gpu, &out[1], rgba);
    let red = u16::from_le_bytes([specular[0], specular[1]]);
    let bias = read(&gpu, &out[4], formats[4]);
    assert_eq!((red, &bias[..2], bias[3]), (ONE, &[0, 0][..], 255));
    assert!((127..=128).contains(&bias[2]));
    assert!(gpu.complaints().is_empty());
}

fn four(v: [u16; 4]) -> [u8; 8] {
    let mut bytes = [0; 8];
    bytes.chunks_exact_mut(2).zip(v).for_each(|(b, v)| b.copy_from_slice(&v.to_le_bytes()));
    bytes
}

#[test]
fn a_broken_texel_takes_those_around_it_and_a_broken_movement_is_none() {
    let Some(gpu) = Gpu::get() else { return };
    let all = Textures::new(&gpu.device).unwrap();
    let (color, vectors) = (made(&all, 0x100, 10), made(&all, 0x200, 34));
    // One broken among ones with a single bright one beside it, one below nought, and a whole broken corner.
    let texel = |x, y| match (x, y) {
        (10, 8) => four([NONE, ONE, ONE, ONE]),
        (11, 8) => four([TWO, TWO, TWO, ONE]),
        (20, 8) => four([0xbc00, ONE, ONE, ONE]),
        (24.., 0..8) => four([ENDLESS; 4]),
        _ => four([ONE; 4]),
    };
    fill(&gpu, &color.resource, DXGI_FORMAT_R16G16B16A16_FLOAT, texel);
    fill(&gpu, &vectors.resource, DXGI_FORMAT_R16G16_FLOAT, |x, _| if x == 3 { [0, 0x7e, 0, 0xbc] } else { [0, 0xbc, 0, 0x3c] });
    for fills in [true, false] {
        let mut copies = [None, None];
        gpu.run(|l| copies = clean_with(&gpu.device, l, [(&color, SIZE), (&vectors, SIZE)], fills));
        let [Some(clean), Some(moved)] = copies else { panic!("no copies") };
        let (clean, moved) = (read(&gpu, &clean, DXGI_FORMAT_R16G16B16A16_FLOAT), read(&gpu, &moved, DXGI_FORMAT_R16G16_FLOAT));
        let at = |x: u32, y: u32| -> [u16; 3] { std::array::from_fn(|i| u16::from_le_bytes([clean[(y * PITCH + 8 * x) as usize + 2 * i], clean[(y * PITCH + 8 * x) as usize + 2 * i + 1]])) };
        assert_eq!(at(10, 8), if fills { [ONE; 3] } else { [0, ONE, ONE] });
        assert_eq!((at(11, 8), at(20, 8), at(5, 5)), ([TWO; 3], [0, ONE, ONE], [ONE; 3]));
        // (Too far inside for the ones around it.)
        assert_eq!((at(31, 0), at(24, 4)), ([0; 3], if fills { [ONE; 3] } else { [0; 3] }));
        assert_eq!((&moved[12..16], &moved[16..20]), (&[0, 0, 0, 0xbc][..], &[0, 0xbc, 0, 0x3c][..]));
    }
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}

#[test]
fn two_masks_become_one_and_a_plain_picture_is_as_large_as_it_is_wanted() {
    let Some(gpu) = Gpu::get() else { return };
    let all = Textures::new(&gpu.device).unwrap();
    let (light, through) = (made(&all, 0x100, 61), made(&all, 0x200, 61));
    fill(&gpu, &light.resource, DXGI_FORMAT_R8_UNORM, |x, _| [if x < 4 { 200 } else { 100 }]);
    fill(&gpu, &through.resource, DXGI_FORMAT_R8_UNORM, |_, y| [if y < 4 { 200 } else { 0 }]);
    let mut both = None;
    gpu.run(|l| {
        let batch = Batch::new(l);
        assert!(mask(&gpu.device, &batch, None, &through, SIZE).is_some());
        both = mask(&gpu.device, &batch, Some(&light), &through, SIZE);
    });
    let bytes = read(&gpu, &both.unwrap(), DXGI_FORMAT_R8_UNORM);
    let at = |x: u32, y: u32| bytes[(y * PITCH + x) as usize];
    assert_eq!([at(0, 8), at(8, 0), at(8, 8)], [255, 255, 0]);
    // The corner of 16x8, twice as large.
    let color = made(&all, 0x300, 10);
    fill(&gpu, &color.resource, DXGI_FORMAT_R16G16B16A16_FLOAT, |x, y| match (x, y) {
        (1, 1) => four([ENDLESS, ONE, ENDLESS, ONE]),
        (0..8, 0..8) => four([ONE; 4]),
        _ => four([TWO, NONE, TWO, ONE]),
    });
    let out = texture(&gpu.device, SIZE, DXGI_FORMAT_R16G16B16A16_FLOAT).unwrap();
    gpu.run(|l| {
        turn(l, &out, Is::Home, Is::Written);
        let rgba = DXGI_FORMAT_R16G16B16A16_FLOAT;
        assert!(large(&gpu.device, l, (&color.resource, rgba), (&out, rgba), [16, 8], SIZE));
        turn(l, &out, Is::Written, Is::Home);
    });
    let bytes = read(&gpu, &out, DXGI_FORMAT_R16G16B16A16_FLOAT);
    let at = |x: u32, y: u32| -> [u16; 2] { std::array::from_fn(|i| u16::from_le_bytes([bytes[(y * PITCH + 8 * x) as usize + 2 * i], bytes[(y * PITCH + 8 * x) as usize + 2 * i + 1]])) };
    assert_eq!([at(0, 0), at(12, 15), at(31, 15)], [[ONE; 2], [ONE; 2], [TWO, 0]]);
    // Read without a clean copy, an endless one is no light: nothing around it is brighter for it.
    for (x, y) in (0..6).flat_map(|y| (0..6).map(move |x| (x, y))) {
        let [red, green] = at(x, y);
        assert!(red <= ONE && green == ONE, "{x}, {y}: {red:04x} {green:04x}");
    }
    assert!(at(2, 2)[0] < ONE);
    assert!(gpu.complaints().is_empty(), "{:?}", gpu.complaints());
}
