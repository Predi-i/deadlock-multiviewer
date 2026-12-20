use super::*;
use std::io::{BufReader, Cursor, Read};

fn full_buffer_reference<R: Read>(mut reader: R) -> Result<Vec<[Vec3; 3]>> {
    let mut hdr = [0; 8];
    reader.read_exact(&mut hdr)?;
    anyhow::ensure!(&hdr[..4] == COLLISION_MAGIC, "bad fixture");
    let count = u32::from_le_bytes(hdr[4..].try_into()?) as usize;
    let mut raw = vec![0u8; count * 36];
    reader.read_exact(&mut raw)?;
    let mut tris = Vec::with_capacity(count);
    for c in raw.chunks_exact(36) {
        let p = |o: usize| {
            Vec3::new(
                f32::from_le_bytes(c[o..o + 4].try_into().unwrap()),
                f32::from_le_bytes(c[o + 4..o + 8].try_into().unwrap()),
                f32::from_le_bytes(c[o + 8..o + 12].try_into().unwrap()),
            )
        };
        tris.push([p(0), p(12), p(24)]);
    }
    Ok(tris)
}

fn encoded(count: usize) -> Vec<u8> {
    let mut data = b"DLC2".to_vec();
    data.extend_from_slice(&(count as u32).to_le_bytes());
    let special = [0, 0x80000000, 0x7fc00001, 0xffc00042, 0x7f800000,
                   0xff800000, 1, 0x007fffff, 0x3f800000];
    for i in 0..count*9 {
        let bits: u32 = if i<9 { special[i] } else { (i as u32).wrapping_mul(2654435761) };
        data.extend_from_slice(&bits.to_le_bytes());
    }
    data
}

fn bits(tris: &[[Vec3; 3]]) -> Vec<[u32;9]> {
    tris.iter().map(|t| std::array::from_fn(|i| t[i/3][i%3].to_bits())).collect()
}

struct Pieces<R>(R);
impl<R: Read> Read for Pieces<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n=buf.len().min(7);
        self.0.read(&mut buf[..n])
    }
}

#[test]
fn collision_cache_matches_scalar_decoder_in_order_with_fragmented_reads() {
    // Includes both reserve paths and a boundary larger than the first stream chunk.
    for n in [0, 1, 3, 4097] {
        let data = encoded(n);
        let expected = bits(&full_buffer_reference(data.as_slice()).unwrap());
        for len in [None, Some(data.len() as u64)] {
            let got = decode_collision(&mut Pieces(data.as_slice()), len).unwrap();
            assert_eq!(bits(&got), expected);
        }
    }
}

#[test]
fn collision_cache_retains_trailing_bytes_and_rejects_bad_headers() {
    let mut data = encoded(1);
    data.extend_from_slice(b"trailing");
    let mut src=Cursor::new(&data);
    assert_eq!(decode_collision(&mut src, Some(data.len() as u64)).unwrap().len(), 1);
    assert_eq!(src.position(), 44);

    for n in [0, 3, 7, 8, 41, 43] {
        let cutoff=&data[..n];
        assert!(decode_collision(&mut &cutoff[..], None).is_err());
        assert!(decode_collision(&mut &cutoff[..], Some(n as u64)).is_err());
    }
    data[0] = 0xff;
    assert!(read_collision_cache(&mut data.as_slice()).is_err());
}

#[test]
fn collision_cache_forged_count_does_not_preallocate_claimed_map() {
    let header = [b'D', b'L', b'C', b'2', 255, 255, 255, 255];
    // An untrusted streamed header must not request 144 GiB up front.
    assert!(read_collision_cache(&mut header.as_slice()).is_err());
    assert!(decode_collision(&mut header.as_slice(), Some(8)).is_err());
    assert!(decode_collision(&mut header.as_slice(), Some(u64::MAX)).is_err());
}

#[test]
#[ignore = "requires DM_MIX_COLLISION and DM_COLLISION_READER=new or old; one algorithm/process"]
fn real_collision_file_reader_run() {
    use std::{fs::File, hint::black_box, time::Instant};
    let path=std::env::var_os("DM_MIX_COLLISION").expect("DM_MIX_COLLISION");
    let mode=std::env::var("DM_COLLISION_READER").expect("DM_COLLISION_READER");
    let file=File::open(path).unwrap();
    let now=Instant::now();
    let tris=match mode.as_str() {
        "new" => read_collision_file(file).unwrap(),
        "old" => full_buffer_reference(BufReader::with_capacity(4*1024*1024,file)).unwrap(),
        _ => panic!("expected new or old"),
    };
    let ms=now.elapsed().as_secs_f64()*1000.;
    let mut hash=0xcbf29ce484222325_u64;
    for tri in black_box(&tris) {
        for p in tri {
            for x in p.to_array() {
                hash=(hash^u64::from(x.to_bits())).wrapping_mul(0x100000001b3);
            }
        }
    }
    assert!(!tris.is_empty());
    eprintln!("DM_COLLISION_READER mode={mode} tris={} digest={hash:016x} read_ms={ms:.3}",tris.len());
}
