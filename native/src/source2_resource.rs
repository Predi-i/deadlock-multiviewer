// Source 2 hashes canonical, uncompiled resource paths with MurmurHash64B.
// Algorithm by Austin Appleby (public domain, smhasher/src/MurmurHash2.cpp).
const M: u32 = 0x5bd1e995;

const fn read_word(bytes: &[u8], start: usize, count: usize) -> u32 {
    let mut value = 0;
    let mut offset = 0;
    while offset < count {
        value |= (bytes[start + offset] as u32) << (offset * 8);
        offset += 1;
    }
    value
}

const fn mix(value: u32) -> u32 {
    let multiplied = value.wrapping_mul(M);
    (multiplied ^ (multiplied >> 24)).wrapping_mul(M)
}

pub const fn resource_id(path: &str) -> u64 {
    let bytes = path.as_bytes();
    let mut high = 0xedabcdef ^ bytes.len() as u32;
    let mut low = 0u32;
    let mut offset = 0;
    while offset + 8 <= bytes.len() {
        high = high.wrapping_mul(M) ^ mix(read_word(bytes, offset, 4));
        low = low.wrapping_mul(M) ^ mix(read_word(bytes, offset + 4, 4));
        offset += 8;
    }
    if offset + 4 <= bytes.len() {
        high = high.wrapping_mul(M) ^ mix(read_word(bytes, offset, 4));
        offset += 4;
    }
    if offset < bytes.len() {
        low = (low ^ read_word(bytes, offset, bytes.len() - offset)).wrapping_mul(M);
    }
    high = (high ^ (low >> 18)).wrapping_mul(M);
    low = (low ^ (high >> 22)).wrapping_mul(M);
    high = (high ^ (low >> 17)).wrapping_mul(M);
    low = (low ^ (high >> 19)).wrapping_mul(M);
    ((high as u64) << 32) | low as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_archive_and_broadcast_ids() {
        for (path, id) in [
            (
                "particles/abilities/ghost/ghost_life_drain_beam.vpcf",
                0x02813e6a3681c1e1,
            ),
            (
                "particles/abilities/ghost/ghost_life_drain.vpcf",
                0x1b51ddd94e1f0c48,
            ),
            (
                "particles/abilities/ghost/ghost_blood_bomb_warning.vpcf",
                0x8707d24d71c90747,
            ),
            (
                "particles/abilities/ghost/ghost_blood_bomb_explode.vpcf",
                0xe6e98cb841bce467,
            ),
            (
                "particles/abilities/ghost/ghost_blood_bomb_spilled_blood.vpcf",
                0x21cb3352d414e798,
            ),
        ] {
            assert_eq!(resource_id(path), id, "{path}");
        }
    }
}
