use anyhow::{Context, Result, ensure};

fn word(block: &[u8], offset: usize) -> Result<[u8; 4]> {
    Ok(block
        .get(offset..offset + 4)
        .context("truncated RERL field")?
        .try_into()?)
}

// Matches the Source 2 external reference list layout documented by ValveResourceFormat.
pub(super) fn names(block: &[u8]) -> Result<Vec<&str>> {
    let start = u32::from_le_bytes(word(block, 0)?) as usize;
    let count = u32::from_le_bytes(word(block, 4)?) as usize;
    let records_end = start
        .checked_add(count.checked_mul(16).context("invalid RERL count")?)
        .context("invalid RERL table")?;
    ensure!(
        count == 0 || (start >= 8 && records_end <= block.len()),
        "invalid RERL table"
    );
    (0..count)
        .map(|index| {
            let name_field = start + index * 16 + 8;
            let relative = i32::from_le_bytes(word(block, name_field)?) as isize;
            let name_offset = name_field
                .checked_add_signed(relative)
                .context("invalid RERL name offset")?;
            let bytes = block
                .get(name_offset..)
                .context("RERL name outside block")?;
            let length = bytes
                .iter()
                .position(|&byte| byte == 0)
                .context("unterminated RERL name")?;
            Ok(std::str::from_utf8(&bytes[..length])?)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_relative_name_and_rejects_truncation() {
        let mut block = vec![0; 24];
        block[0..4].copy_from_slice(&8u32.to_le_bytes());
        block[4..8].copy_from_slice(&1u32.to_le_bytes());
        block[16..20].copy_from_slice(&8i32.to_le_bytes());
        block.extend(b"materials/particle/test.vtex\0");
        assert_eq!(names(&block).unwrap(), ["materials/particle/test.vtex"]);
        block.pop();
        assert!(names(&block).is_err());
    }
}
