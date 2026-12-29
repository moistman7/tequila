//! Samplers in programs, and the places the driver gives them (`docs/PC_RENDER.md`, "Samplers in programs").
//!
//! NVIDIA's driver has a table of all different ones, in the order it hears of them, which is when a root signature with one is made. What it compiles
//! has their places in that table in it, and what it compiled is kept from run to run ([`super::compiled`]). In a run with another order such a
//! pipeline reads through other samplers, and nobody says so: a table of colours was read without mixing, and faces had blotches. So a device hears of
//! all that the game's programs have before anything else is made with it, always in the order of [`ORDER`], and they stay ([`take`]).
//!
//! Somebody else may have been first all the same (an overlay, a mod). So one program is kept with the others that reads through every sampler of the
//! list, and has to read what it should before any kept pipeline is used ([`hold`]).
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::path::Path;

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::bindings::StaticSampler;
use super::compiled;
use crate::d3d::err;

/// The parts of a [`StaticSampler`] one after the other, the decimals as their words.
type Words = [u32; 10];

/// New ones come at the end (of [`WIDE`]), and none ever moves: what is on players' disks was compiled with these places.
const ORDER: [Words; 27] = [
    [0x15, 3, 3, 3, 0, 1, 1, 0, 0, TWELVE],
    [0x15, 1, 1, 1, 0, 1, 1, 0, 0, TWELVE],
    [0x00, 3, 3, 3, 0, 1, 1, 0, 0, TWELVE],
    [0x14, 3, 3, 3, 0, 1, 1, 0, 0, TWELVE],
    [0x95, 4, 4, 3, 0, 1, 4, 2, 0, TWELVE],
    [0x15, 4, 4, 3, 0, 1, 1, 2, 0, TWELVE],
    [0x15, 4, 4, 4, 0, 1, 1, 0, 0, TWELVE],
    [0x00, 1, 1, 1, 0, 1, 1, 0, 0, TWELVE],
    [0x95, 3, 3, 3, 0, 1, 4, 0, 0, TWELVE],
    [0x14, 1, 1, 1, 0, 1, 1, 0, 0, TWELVE],
    [0x55, 1, 1, 1, 0, 4, 1, 0, 0, TWELVE],
    [0x00, 4, 4, 4, 0, 1, 1, 0, 0, TWELVE],
    [0x15, 3, 1, 1, 0, 1, 1, 0, 0, TWELVE],
    [0x14, 1, 1, 4, 0, 1, 1, 0, 0, TWELVE],
    [0x55, 4, 4, 4, 0, 4, 1, 0, 0, TWELVE],
    [0x14, 4, 4, 4, 0, 1, 1, 0, 0, TWELVE],
    [0x55, 3, 3, 3, 0, 4, 1, 0, 0, TWELVE],
    [0x55, 3, 3, 3, 0, 8, 1, 0, 0, TWELVE],
    [0x55, 1, 1, 1, 0xbfc0_0000, 2, 1, 0, 0, TWELVE],
    [0x15, 4, 4, 4, 0, 1, 1, 2, 0, TWELVE],
    [0x15, 1, 1, 1, 0xbf00_0000, 1, 1, 0, 0, TWELVE],
    [0x15, 3, 4, 1, 0, 1, 1, 0, 0, TWELVE],
    [0x15, 4, 4, 1, 0, 1, 1, 0, 0, TWELVE],
    [0x00, 4, 4, 1, 0, 1, 1, 0, 0, TWELVE],
    [0x15, 3, 3, 1, 0, 1, 1, 0, 0, TWELVE],
    [0x15, 2, 2, 2, 0, 1, 1, 0, 0, TWELVE],
    [0x00, 3, 3, 1, 0, 1, 1, 0, 0, TWELVE],
];
/// The anisotropic ones of [`ORDER`] with 16 texels ([`texels`]). They take their places behind it whether they are wanted or not, so the places above
/// stay what they were and the probe goes on telling of them: whoever comes before these comes before those too. New ones come at the end here as well,
/// and none can go to [`ORDER`] anymore. Adapted from VK v0.9.2 (GPL-3.0-or-later).
const WIDE: [Words; 4] = [
    [0x55, 1, 1, 1, 0, 16, 1, 0, 0, TWELVE],
    [0x55, 4, 4, 4, 0, 16, 1, 0, 0, TWELVE],
    [0x55, 3, 3, 3, 0, 16, 1, 0, 0, TWELVE],
    [0x55, 1, 1, 1, 0xbfc0_0000, 16, 1, 0, 0, TWELVE],
];
/// 12.0
const TWELVE: u32 = 0x4140_0000;
/// What each of them reads between the two texels 0 and 1 of the first row, at the upper edge, of a texture whose second row is 1 and 1. (One texel: 1.
/// Mixed: a half, and that with what is past the edge: itself, black, white or the second row.)
const READS: [f32; 27] = [
    0.5, 0.75, 1.0, 0.5, 0.75, 0.75, 0.25, 1.0, 0.5, 0.75, 0.75, 1.0, 0.75, 0.75, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 0.75, 0.25, 0.25, 1.0, 0.5, 0.5, 1.0,
];
const PROBE: &[u8] = include_bytes!("../../shaders/sampler_places.dxil");
/// The probe's number and the driver's blob, with a head and a sum: it is checked before the driver sees it. V0.7's was just the number and the
/// blob: there is nothing to check in it, and the driver may refuse it.
const FILE: &str = "places.bin";
const TAG: &[u8; 8] = b"HPCPLAC2";
const MAX_FILE: u64 = 16 << 20;

// Include the probe program and its root signature in the checksum. Changing either
// would otherwise send a well-formed blob for a different pipeline to the driver.
fn checksum(data: &[u8]) -> blake3::Hash {
    let mut sum = blake3::Hasher::new();
    sum.update(PROBE);
    for word in ORDER.iter().flatten() {
        sum.update(&word.to_le_bytes());
    }
    sum.update(data).finalize()
}

fn record(head: &[u8; compiled::HEAD], number: u32, blob: &[u8]) -> Vec<u8> {
    let mut bytes = [&TAG[..], head, &number.to_le_bytes(), blob].concat();
    bytes.extend_from_slice(checksum(&bytes).as_bytes());
    bytes
}

fn checked<'a>(bytes: &'a [u8], head: &[u8; compiled::HEAD]) -> Option<(u32, &'a [u8])> {
    let (data, sum) = bytes.split_last_chunk::<32>()?;
    let (number, blob) = data.strip_prefix(TAG)?.strip_prefix(head)?.split_first_chunk::<4>()?;
    (!blob.is_empty() && checksum(data).as_bytes() == sum).then_some((u32::from_le_bytes(*number), blob))
}

fn load(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    match std::fs::File::open(path) {
        Ok(file) => {
            file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_FILE {
                tracing::warn!("PC renderer: oversized sampler probe in {}", path.display());
                bytes.clear();
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(bytes)
}

fn save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(std::io::Error::other("compiled sampler probe too large to keep"));
    }
    let beside = path.with_extension("new");
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&beside)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // Windows replaces no file that is read-only.
        if let Ok(m) = std::fs::metadata(path)
            && m.permissions().readonly()
        {
            let mut open = m.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            open.set_readonly(false);
            std::fs::set_permissions(path, open)?;
        }
        std::fs::rename(&beside, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

fn words(s: &StaticSampler) -> Words {
    let [u, v, w] = s.address;
    [s.filter, u, v, w, s.lod_bias.to_bits(), s.max_anisotropy, s.comparison, s.border, s.min_lod.to_bits(), s.max_lod.to_bits()]
}

/// How many texels a program's own sampler takes at most. `wide` ([`super::samplers::programs_finer`]): 16 if it is an anisotropic one of the list, as
/// those the engine makes do. The ground and other surfaces are read through such ones, which ask for 2 to 8.
pub(super) fn texels(s: &StaticSampler, wide: bool) -> u32 {
    let mut finer = words(s);
    finer[5] = 16;
    if wide && s.max_anisotropy > 1 && WIDE.contains(&finer) { 16 } else { s.max_anisotropy }
}

/// Whether each of these has its place in every run, also with more [`texels`]. What has another one is of no use on disk.
pub(super) fn lasting(samplers: &[StaticSampler]) -> bool {
    samplers.iter().all(|s| ORDER.contains(&words(s)))
}

/// A root signature with these samplers, a texture (`t0`, in a table) and a buffer to write (`u0`). (`number`: with another one it is another
/// signature to the driver.)
fn signature(device: &ID3D12Device, samplers: &[Words], number: u32) -> Result<ID3D12RootSignature, String> {
    let described: Vec<_> = samplers
        .iter()
        .zip(0..)
        .map(|(&[filter, u, v, w, bias, samples, comparison, border, least, most], register)| D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER(filter as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(u as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(v as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(w as i32),
            MipLODBias: f32::from_bits(bias),
            MaxAnisotropy: samples,
            ComparisonFunc: D3D12_COMPARISON_FUNC(comparison as i32),
            BorderColor: D3D12_STATIC_BORDER_COLOR(border as i32),
            MinLOD: f32::from_bits(least),
            MaxLOD: f32::from_bits(most),
            ShaderRegister: register,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        })
        .collect();
    let texture = D3D12_DESCRIPTOR_RANGE1 { RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV, NumDescriptors: 1, ..Default::default() };
    let parameters = [
        D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER1_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &texture } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER1 { ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV, ..Default::default() },
        D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                // (The highest spaces are Windows' own.)
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: number & 0x7fff_ffff, Num32BitValues: 1 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: parameters.len() as u32,
                pParameters: parameters.as_ptr(),
                NumStaticSamplers: described.len() as u32,
                pStaticSamplers: described.as_ptr(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
            },
        },
    };
    let what = "a root signature with samplers";
    // SAFETY: all the description points at lives through the call; the blob is read within its size.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        D3D12SerializeVersionedRootSignature(&desc, &mut blob, None).map_err(err(what))?;
        let blob = blob.ok_or("a root signature of no bytes")?;
        device.CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())).map_err(err(what))
    }
}

/// Every sampler of the list takes its place, for a device nothing was made with yet. They have it for as long as what comes back is there.
pub(super) fn take(device: &ID3D12Device) -> Result<Vec<ID3D12RootSignature>, String> {
    ORDER.iter().chain(&WIDE).map(|&w| signature(device, &[w], 0)).collect()
}

const WHAT: &str = "a pipeline that reads through samplers";

/// The program that reads through every sampler of the list, with what the driver made of it before, if that is known. Or what the driver says of it.
fn probe(device: &ID3D12Device, number: u32, before: &[u8]) -> Result<windows::core::Result<(ID3D12RootSignature, ID3D12PipelineState)>, String> {
    let signature = signature(device, &ORDER, number)?;
    let mut desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(signature.clone())),
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: PROBE.as_ptr().cast(), BytecodeLength: PROBE.len() },
        ..Default::default()
    };
    if !before.is_empty() {
        desc.CachedPSO = D3D12_CACHED_PIPELINE_STATE { pCachedBlob: before.as_ptr().cast(), CachedBlobSizeInBytes: before.len() };
    }
    // SAFETY: a description that lives for the call.
    let made = unsafe { device.CreateComputePipelineState(&desc) };
    // SAFETY: the reference taken above, given back once.
    unsafe { ManuallyDrop::drop(&mut desc.pRootSignature) };
    Ok(made.map(|state| (signature, state)))
}

/// Whether the driver says that what was kept is not for it. Anything else (no memory left, a lost card) says nothing about what is kept.
fn refused(e: &windows::core::Error) -> bool {
    use windows::Win32::Foundation::{D3D12_ERROR_ADAPTER_NOT_FOUND, D3D12_ERROR_DRIVER_VERSION_MISMATCH, E_FAIL, E_INVALIDARG};
    [D3D12_ERROR_ADAPTER_NOT_FOUND, D3D12_ERROR_DRIVER_VERSION_MISMATCH, E_INVALIDARG, E_FAIL].contains(&e.code())
}

/// Memory for the program: for the processor to write, for it to read, or the card's own.
fn memory(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Result<ID3D12Resource, String> {
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) }.map_err(err("memory for reading through samplers"))?;
    made.ok_or_else(|| "no memory for reading through samplers".to_owned())
}

/// What the program reads.
fn read(device: &ID3D12Device, queue: &ID3D12CommandQueue, signature: &ID3D12RootSignature, state: &ID3D12PipelineState) -> Result<[f32; 27], String> {
    const PITCH: u32 = D3D12_TEXTURE_DATA_PITCH_ALIGNMENT;
    let what = "reading through samplers";
    let bytes = |width: u64, flags| D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: width,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let plane = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 2,
        Height: 2,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R32_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let size = size_of_val(&READS) as u64;
    let rows = memory(device, D3D12_HEAP_TYPE_UPLOAD, &bytes(2 * u64::from(PITCH), D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ)?;
    let texture = memory(device, D3D12_HEAP_TYPE_DEFAULT, &plane, D3D12_RESOURCE_STATE_COPY_DEST)?;
    let (unordered, common) = (D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
    let written = memory(device, D3D12_HEAP_TYPE_DEFAULT, &bytes(size, unordered), common)?;
    let back = memory(device, D3D12_HEAP_TYPE_READBACK, &bytes(size, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST)?;
    let turned = |of: &ID3D12Resource, before, after| D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer the barrier never releases.
                pResource: unsafe { std::mem::transmute_copy(of) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
        ..Default::default()
    };
    // SAFETY: plain creations; writes and reads within the buffers; one list, run to its end before anything of it goes.
    unsafe {
        let mut at = std::ptr::null_mut();
        rows.Map(0, None, Some(&mut at)).map_err(err(what))?;
        at.cast::<[f32; 2]>().write_unaligned([0.0, 1.0]);
        at.byte_add(PITCH as usize).cast::<[f32; 2]>().write_unaligned([1.0, 1.0]);
        rows.Unmap(0, None);
        let heap = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            ..Default::default()
        };
        let view: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&heap).map_err(err(what))?;
        device.CreateShaderResourceView(&texture, None, view.GetCPUDescriptorHandleForHeapStart());
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(err(what))?;
        let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, state).map_err(err(what))?;
        let place = |of: &ID3D12Resource, kind, what| D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(of), Type: kind, Anonymous: what };
        let laid = D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R32_FLOAT, Width: 2, Height: 2, Depth: 1, RowPitch: PITCH };
        let laid = D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: laid } };
        let whole = D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 };
        let from = place(&rows, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, laid);
        l.CopyTextureRegion(&place(&texture, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, whole), 0, 0, 0, &from, None);
        l.ResourceBarrier(&[turned(&texture, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
        l.SetDescriptorHeaps(&[Some(view.clone())]);
        l.SetComputeRootSignature(signature);
        l.SetComputeRootDescriptorTable(0, view.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootUnorderedAccessView(1, written.GetGPUVirtualAddress());
        l.Dispatch(1, 1, 1);
        l.ResourceBarrier(&[turned(&written, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        l.CopyBufferRegion(&back, 0, &written, 0, size);
        l.Close().map_err(err(what))?;
        queue.ExecuteCommandLists(&[Some(l.cast().map_err(err(what))?)]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(err(what))?;
        queue.Signal(&fence, 1).map_err(err(what))?;
        // (Without an event the call itself waits.)
        fence.SetEventOnCompletion(1, Default::default()).map_err(err(what))?;
        device.GetDeviceRemovedReason().map_err(err(what))?;
        back.Map(0, None, Some(&mut at)).map_err(err(what))?;
        let read = at.cast::<[f32; 27]>().read_unaligned();
        back.Unmap(0, None);
        Ok(read)
    }
}

/// What the probe says of the pipelines that are kept in a folder.
#[derive(Debug)]
pub(super) enum Held {
    /// They read through the right samplers.
    Good,
    /// Nothing there can say so anymore: they are to be compiled anew. And why.
    Rebuild(String),
}

/// The probe of v0.7: its number and the driver's blob, without a head and a sum. No other release wrote it so.
fn bare(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (number, blob) = bytes.split_first_chunk::<4>()?;
    (!blob.is_empty() && !bytes.starts_with(TAG) && !TAG.starts_with(bytes)).then(|| (u32::from_le_bytes(*number), blob))
}

/// Whether what was compiled in the runs before reads through the right samplers in this one: the program in `folder` says so. The first run there
/// compiles it. An error: nothing that is kept there may be used now, and it may be good in another run.
pub(super) fn hold(device: &ID3D12Device, queue: &ID3D12CommandQueue, folder: &Path) -> Result<Held, String> {
    let path = folder.join(FILE);
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    let head = compiled::card(device)?;
    let bytes = load(&path).map_err(io)?;
    let populated = match std::fs::metadata(folder.join(compiled::LIST)) {
        Ok(m) => m.len() > compiled::HEAD as u64,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(io(e)),
    };
    // v0.7's is taken only beside pipelines: `Compiled::open` has seen by then that they are of this card, driver and runtime, and the probe is as old as
    // they are. It is never compiled anew to be compared: a driver does not make the same bytes twice, and those who came from v0.7 could not start.
    let before = match checked(&bytes, &head) {
        Some((number, blob)) => Some((number, blob, false)),
        None => bare(&bytes).filter(|_| populated).map(|(number, blob)| (number, blob, true)),
    };
    let before = match before {
        None => None,
        Some((number, blob, bare)) => match probe(device, number, blob)? {
            Ok((signature, state)) => Some((signature, state, bare.then(|| record(&head, number, blob)))),
            Err(e) if refused(&e) => {
                tracing::warn!("PC renderer: the driver does not take the kept sampler probe: {e}");
                None
            }
            Err(e) => return Err(err(WHAT)(e)),
        },
    };
    let anew = before.is_none();
    let (signature, state, new) = match before {
        Some(before) => before,
        None => {
            // Another number than any before: the driver has no answer ready for it.
            let number = std::time::UNIX_EPOCH.elapsed().map_or(1, |t| (t.as_nanos() / 100) as u32);
            let (signature, state) = probe(device, number, &[])?.map_err(err(WHAT))?;
            let blob = super::pipelines::blob(&state).filter(|b| !b.is_empty()).ok_or("no compiled sampler probe")?;
            (signature, state, Some(record(&head, number, &blob)))
        }
    };
    let read = read(device, queue, &signature, &state)?;
    if read == READS {
        // A new probe says nothing about older pipelines. It does say that this card compiles and runs one now, so that they are not thrown away for a
        // failure that has nothing to do with them.
        if anew && populated {
            return Ok(Held::Rebuild(format!("missing or damaged sampler probe for the pipelines in {}", folder.display())));
        }
        if let Some(new) = new {
            match save(&path, &new) {
                Ok(()) => {}
                // V0.7's holds as it is. It is written with a head and a sum in another run.
                Err(e) if !anew => tracing::warn!("PC renderer: {}: {e}; the sampler probe stays as it was", path.display()),
                Err(e) => return Err(io(e)),
            }
        }
        return Ok(Held::Good);
    }
    let wrong = read.iter().zip(&READS).filter(|(a, b)| a != b).count();
    Err(if anew {
        format!("{wrong} of {} samplers in a new program do not read what they should: {read:?}", READS.len())
    } else {
        format!("another part of this process (an overlay? a mod?) had samplers before the game's: {wrong} of {} would be others", READS.len())
    })
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::render::pack::{Pack, tests::real};
    use crate::render::testgpu::Gpu;

    const ASKED: &str = "TEQUILA_TEST_PLACES";
    /// Somebody else's samplers.
    const OTHERS: [Words; 2] = [[0x15, 1, 1, 1, 0, 1, 1, 0, 0, 0x4000_0000], [0x15, 4, 4, 4, 0, 1, 1, 0, 0, 0x4000_0000]];

    #[test]
    fn only_complete_probes_for_this_device_reach_the_driver() {
        let head = [13; compiled::HEAD];
        let blob = b"cached probe";
        let bytes = record(&head, 17, blob);
        assert_eq!(checked(&bytes, &head), Some((17, &blob[..])));
        assert!(checked(&bytes, &[14; compiled::HEAD]).is_none());
        assert!(checked(&record(&head, 17, &[]), &head).is_none());
        for i in 0..bytes.len() {
            assert!(checked(&bytes[..i], &head).is_none());
            let mut damaged = bytes.clone();
            damaged[i] ^= 1;
            assert!(checked(&damaged, &head).is_none());
        }
    }

    #[test]
    fn no_sampler_stands_in_the_list_twice() {
        for (i, w) in ORDER.iter().enumerate() {
            assert!(!ORDER[..i].contains(w), "{i}");
        }
        // One place further, and most read something else.
        assert!(READS.windows(2).filter(|p| p[0] != p[1]).count() > 12);
        let of = |max_lod| StaticSampler { filter: 0x15, address: [3; 3], lod_bias: 0.0, max_anisotropy: 1, comparison: 1, border: 0, min_lod: 0.0, max_lod };
        assert!(lasting(&[]) && lasting(&[of(12.0), of(12.0)]));
        assert!(!lasting(&[of(12.0), of(11.0)]));
    }

    #[test]
    fn anisotropic_samplers_in_programs_take_16_texels_and_have_a_place() {
        let of = |&[filter, u, v, w, bias, max_anisotropy, comparison, border, min, max]: &Words| StaticSampler {
            filter,
            address: [u, v, w],
            lod_bias: f32::from_bits(bias),
            max_anisotropy,
            comparison,
            border,
            min_lod: f32::from_bits(min),
            max_lod: f32::from_bits(max),
        };
        let mut raised = Vec::new();
        for w in &ORDER {
            let s = of(w);
            assert_eq!(texels(&s, false), w[5], "as the engine wants it");
            let now = Words::from([w[0], w[1], w[2], w[3], w[4], texels(&s, true), w[6], w[7], w[8], w[9]]);
            if w[0] == 0x55 {
                assert!(WIDE.contains(&now), "{w:x?}");
                raised.push(now);
            } else {
                assert_eq!(&now, w, "points, plain mixes and those that compare stay");
            }
        }
        assert_eq!(raised.len(), 5);
        for (i, w) in WIDE.iter().enumerate() {
            assert!(raised.contains(w) && !ORDER.contains(w) && !WIDE[..i].contains(w), "{i}");
        }
        // One that is in no list keeps what it has: with more it would still have no place.
        let other = StaticSampler { max_lod: 11.0, ..of(&WIDE[0]) };
        assert_eq!(texels(&StaticSampler { max_anisotropy: 4, ..other }, true), 4);
    }

    #[test]
    #[ignore = "needs a pack (`TEQUILA_TEST_PACK`)"]
    fn the_games_programs_have_no_other_samplers() {
        let pack = Pack::open(&real()).unwrap();
        let mut each = [0; ORDER.len()];
        let mut others = std::collections::BTreeMap::<Words, u32>::new();
        let mut programs = 0;
        for (hash, stage) in pack.programs() {
            let Some(found) = pack.find(hash, stage) else { continue };
            programs += 1;
            for w in found.bindings.static_samplers.iter().map(words) {
                match ORDER.iter().position(|o| *o == w) {
                    Some(place) => each[place] += 1,
                    None => *others.entry(w).or_default() += 1,
                }
            }
        }
        println!("{programs} programs; each of the list in so many: {each:?}; others: {others:x?}");
        assert!(others.is_empty());
    }

    /// A process of its own for `what_is_kept_is_used_only_with_the_same_places`: a device's table lasts as long as its process.
    #[test]
    #[ignore = "a part of another test"]
    fn one_run() {
        let Ok(asked) = std::env::var(ASKED) else { return };
        let (others, folder) = asked.split_once(';').unwrap();
        let gpu = Gpu::get().expect("a card");
        let _theirs = (others == "first").then(|| OTHERS.map(|w| signature(&gpu.device, &[w], 0).expect("another's root signature")));
        let _places = take(&gpu.device).expect("the places");
        let began = std::time::Instant::now();
        let held = hold(&gpu.device, &gpu.queue, Path::new(folder));
        println!("HELD {held:?} after {:.1} ms", began.elapsed().as_secs_f64() * 1000.0);
        // Some of these runs are there for a blob that is damaged: the debug layer says so.
        let complaints: Vec<_> = gpu.complaints().into_iter().filter(|c| !c.contains("could not be understood")).collect();
        assert_eq!(complaints, Vec::<String>::new());
    }

    #[test]
    fn what_is_kept_is_used_only_with_the_same_places() {
        if Gpu::get().is_none() {
            return;
        }
        let folder = std::env::temp_dir().join(format!("tequila-places-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let run = |others: &str| {
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "render::sampler_places::tests::one_run", "--ignored", "--nocapture"])
                .env(ASKED, format!("{others};{}", folder.display()))
                .output()
                .expect("a process");
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
            let held = said.lines().find_map(|l| l.split_once("HELD ")).unwrap_or_else(|| panic!("{said}")).1.to_owned();
            println!("others {others}: {held}");
            held
        };
        assert!(run("none").starts_with("Ok(Good"), "compiled");
        assert!(run("none").starts_with("Ok(Good"), "kept");
        let file = folder.join(FILE);
        let saved = std::fs::read(&file).unwrap();
        // What v0.7 left beside its pipelines is taken as it is, and written with a head and a sum.
        let legacy = &saved[TAG.len() + compiled::HEAD..saved.len() - 32];
        let list = folder.join(compiled::LIST);
        std::fs::write(&list, [0; compiled::HEAD + 48]).unwrap();
        std::fs::write(&file, legacy).unwrap();
        assert!(run("none").starts_with("Ok(Good"), "v0.7's");
        assert_eq!(std::fs::read(&file).unwrap(), saved);
        // A copied one can be read-only: Windows replaces no such file.
        std::fs::write(&file, legacy).unwrap();
        let mut locked = std::fs::metadata(&file).unwrap().permissions();
        locked.set_readonly(true);
        std::fs::set_permissions(&file, locked).unwrap();
        assert!(run("none").starts_with("Ok(Good"), "v0.7's, read-only");
        assert_eq!(std::fs::read(&file).unwrap(), saved);
        // It is still what tells of others' samplers. (Other makers' cards have no such table, and it holds there, too.)
        std::fs::write(&file, legacy).unwrap();
        let mixed = run("first");
        if !mixed.starts_with("Ok(Good") {
            assert!(mixed.contains("had samplers before the game's"), "{mixed}");
            assert_eq!(std::fs::read(&file).unwrap(), legacy, "for a run without them");
        }
        // Where nothing can tell what the pipelines read through, they are made anew, and the game starts.
        for (what, bytes) in [("cut in the tag", &saved[..6]), ("cut to one byte", &legacy[..5]), ("cut in half", &legacy[..legacy.len() / 2]), ("torn", &saved[..saved.len() - 1]), ("empty", &[][..])] {
            std::fs::write(&file, bytes).unwrap();
            let held = run("none");
            assert!(held.starts_with("Ok(Rebuild"), "{what}: {held}");
            assert_eq!(std::fs::read(&file).unwrap(), bytes, "{what}");
        }
        std::fs::remove_file(&file).unwrap();
        assert!(run("none").starts_with("Ok(Rebuild"), "without one");
        assert!(!file.exists());
        std::fs::remove_file(list).unwrap();
        std::fs::write(&file, saved).unwrap();
        let mixed = run("first");
        assert!(mixed.contains("had samplers before the game's") || mixed.starts_with("Ok(Good"), "{mixed}");
        assert!(run("none").starts_with("Ok(Good"), "and it is still good");
        std::fs::write(folder.join(FILE), b"nonsense").unwrap();
        assert!(run("nonsense").starts_with("Ok(Good"), "refused, and made anew");
        assert!(run("none").starts_with("Ok(Good"), "kept again");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
