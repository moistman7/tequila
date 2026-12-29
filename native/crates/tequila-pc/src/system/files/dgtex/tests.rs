use super::super::{
    GameFile, reads,
    tests::{Folder, packed, threads},
};
use super::*;
use std::os::windows::ffi::OsStrExt;

fn open(path: &Path, pool: Option<&'static Pool>) -> GameFile {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    GameFile::with_pool(File::open(&path, "g:\\data\\ttdb\\demo.ttpf").unwrap(), pool).unwrap()
}

fn read(file: &GameFile, offset: u64, size: usize) -> Vec<u8> {
    let mut buffer = vec![0; size];
    let jobs = file.reads(offset, buffer.as_mut_ptr() as usize, size as u64).unwrap();
    assert!(reads::now(jobs));
    buffer
}

fn texture(add: bool, id: u64, value: u8) -> Vec<u8> {
    let mut data = vec![0u8; HEADER + 8192];
    let name = b"Data\\TTDB\\Demo.ttpf";
    data[..4].copy_from_slice(b"DGTX");
    data[4] = 2;
    data[8] = if add { 2 } else { 1 };
    data[12..16].copy_from_slice(&65536u32.to_le_bytes());
    data[16..24].copy_from_slice(&id.to_le_bytes());
    data[35] = 0xA0;
    data[40..44].copy_from_slice(&8192u32.to_le_bytes());
    data[44] = 2;
    data[49] = 16;
    data[53] = 16;
    data[176] = name.len() as u8;
    data[178..178 + name.len()].copy_from_slice(name);
    data[HEADER..].fill(value);
    data
}

fn stock() -> Vec<u8> {
    let mut index = vec![0u8; 4096];
    index[..4].copy_from_slice(b"ETPF");
    index[8] = 1;
    index[32] = 9;
    index[40..48].copy_from_slice(b"metadata");
    packed(&[(0, index), (0, vec![77; 4096])])
}

#[test]
fn replacements_and_additions_work_through_the_native_reader() {
    threads();
    let dir = Folder::new("dgtex-views");
    let path = dir.0.join("demo.ttpf");
    let original = stock();
    fs::write(&path, &original).unwrap();
    fs::write(dir.0.join("first.dgtex"), texture(false, 9, 21)).unwrap();
    fs::write(dir.0.join("last.DGTEX"), texture(false, 9, 22)).unwrap();
    fs::write(dir.0.join("add.dgtex"), texture(true, 11, 33)).unwrap();
    fs::write(dir.0.join("sort-before.dgtex"), texture(true, 8, 66)).unwrap();
    let index = Box::leak(Box::new(scan(&dir.0)));
    let pool = index.get("data/ttdb/demo.ttpf");
    let file = open(&path, pool);
    assert_eq!(file.bytes, 131072 + 8192);
    let records = read(&file, 0, 72);
    assert_eq!(number(&records, 8), 2);
    assert_eq!(number(&records, 24), 0xA0000010);
    assert_eq!(number(&records, 40), 0xA0000020);
    assert_eq!(key(&records[48..]), 9);
    assert_eq!(key(&records[56..]), 11);
    assert_eq!(&records[64..], b"metadata");
    assert_eq!(read(&file, 49, 21), records[49..70]);
    assert_eq!(read(&file, 4096, 4096), vec![77; 4096]);
    assert_eq!(read(&file, 65536, 8192), vec![22; 8192]);
    assert_eq!(read(&file, 131072 + 4094, 4), vec![33; 4]);
    assert!(file.reads(file.bytes, 0, 1).is_none());
    assert_eq!(fs::read(&path).unwrap(), original);
    let plain = open(&path, None);
    assert_eq!(plain.bytes, 8192);
    assert_eq!(read(&plain, 8, 4), 1u32.to_le_bytes());
}

#[test]
fn invalid_header_piece_sizes_or_paths_are_ignored() {
    for (offset, byte) in [
        (0, 0),
        (4, 1),
        (8, 3),
        (12, 1),
        (40, 1),
        (44, 0),
        (44, 33),
        (48, 1),
        (176, 0),
        (178, b'/'),
    ] {
        let mut data = texture(false, 9, 22);
        data[offset] = byte;
        assert!(parse(data[..HEADER].try_into().unwrap(), PathBuf::new(), data.len() as u64).is_none());
    }
    assert!(chunk(1 << 34, 0).is_none());
    assert!(chunk(0, 1 << 33).is_none());
}

#[test]
fn a_failed_plan_keeps_the_stock_table_and_bytes() {
    threads();
    let dir = Folder::new("dgtex-missing");
    let path = dir.0.join("demo.ttpf");
    fs::write(&path, stock()).unwrap();
    let replacement = dir.0.join("replacement.dgtex");
    fs::write(&replacement, texture(false, 9, 11)).unwrap();
    let index = Box::leak(Box::new(scan(&dir.0)));
    fs::remove_file(replacement).unwrap();
    let file = open(&path, index.get("data/ttdb/demo.ttpf"));
    assert_eq!(file.bytes, 8192);
    assert_eq!(read(&file, 4096, 4096), vec![77; 4096]);
}

// Opt-in round trip against a local game and an installed loose pack.
// No files are written in either directory.
#[test]
#[ignore = "requires TEQUILA_TEST_GAME and TEQUILA_TEST_TEXTURES"]
fn installed_pools_read_the_expected_texels() {
    threads();
    let root = PathBuf::from(std::env::var_os("TEQUILA_TEST_GAME").unwrap());
    let folder = PathBuf::from(std::env::var_os("TEQUILA_TEST_TEXTURES").unwrap());
    let pools = Box::leak(Box::new(scan(&folder)));
    assert!(!pools.is_empty());
    let mut replaced = 0;
    let mut added = 0;
    for (name, pool) in pools.iter() {
        let path = root.join(name);
        let file = open(&path, Some(pool));
        let header = read(&file, 0, 16);
        let count = number(&header, 8) as usize;
        assert!(count <= 1_000_000);
        let records = read(&file, 16, count * 16);
        let index = read(&file, 16 + (count * 16) as u64, count * 8);
        let ids: Vec<_> = index.chunks_exact(8).map(key).collect();
        for (id, item) in &pool.items {
            let slot = ids.binary_search(id).unwrap();
            let at = u64::from(number(&records, slot * 16 + 8) & PAGE_MASK) * PART;
            let data = fs::read(&item.path).unwrap();
            assert!(read(&file, at, item.bytes) == data[HEADER..], "failed {name} / {id:016X}");
            if item.add {
                added += 1;
            } else {
                replaced += 1;
            }
        }
        println!("{name}: {} textures verified", pool.items.len());
    }
    println!("{replaced} replacements, {added} additions");
}
