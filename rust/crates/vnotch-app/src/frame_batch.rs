//! Read one bounded batch of losslessly encoded WPF frames from the test runner.
//! Captures interleave DPIs, whereas comparisons reuse a renderer for each DPI.
use crate::Result;
use std::collections::HashMap;
use std::io::{self, Read};
use std::path::Path;
use std::sync::OnceLock;

const MAX_BATCH: usize = 512 * 1024 * 1024;
const MAX_FRAME: usize = 16 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_rejects_invalid_sizes_duplicates_and_partial_captures() -> Result<()> {
        let record = [5, 0, 0, 0, 2, 0, 0, 0, b'a', b'.', b'p', b'n', b'g', 1, 2];
        let batch = read_batch(&record[..], record.len())?;
        assert_eq!(batch["a.png"], [1, 2]);
        assert!(read_batch(&record[..14], record.len()).is_err());
        assert!(read_batch(&record[..], MAX_BATCH + 1).is_err());
        assert!(read_batch(&record[..], 13).is_err());
        assert!(read_batch(&record.repeat(2)[..], 2 * record.len()).is_err());
        Ok(())
    }
}

type Frames = HashMap<String, Vec<u8>>;

fn read_size(input: &mut impl Read) -> Result<usize> {
    let mut bytes = [0_u8; 4];
    input.read_exact(&mut bytes)?;
    Ok(usize::try_from(u32::from_le_bytes(bytes))?)
}

fn read_batch(mut input: impl Read, mut remaining: usize) -> Result<Frames> {
    if remaining == 0 || remaining > MAX_BATCH {
        return Err("Invalid WPF batch size".into());
    }
    let mut frames = HashMap::new();
    while remaining > 0 {
        let name_len = read_size(&mut input)?;
        let size = read_size(&mut input)?;
        if !(1..=4096).contains(&name_len)
            || !(1..=MAX_FRAME).contains(&size)
            || frames.len() >= 32_768
        {
            return Err("Invalid WPF frame record".into());
        }
        remaining = remaining
            .checked_sub(8 + name_len + size)
            .ok_or("Truncated WPF batch")?;
        let mut key = vec![0; name_len];
        input.read_exact(&mut key)?;
        let name = String::from_utf8(key)?;
        let mut png = vec![0; size];
        input.read_exact(&mut png)?;
        if frames.insert(name.clone(), png).is_some() {
            return Err(format!("Duplicate WPF frame {name}").into());
        }
    }
    Ok(frames)
}

pub fn open(path: impl AsRef<Path>) -> Result<image::DynamicImage> {
    static BATCH: OnceLock<std::result::Result<Frames, String>> = OnceLock::new();
    let path = path.as_ref();
    let Some(length) = std::env::var_os("VNOTCH_FRAME_BYTES") else {
        return Ok(image::open(path)?);
    };
    let frames = BATCH
        .get_or_init(|| {
            let size = length
                .to_string_lossy()
                .parse::<usize>()
                .map_err(|error| error.to_string())?;
            read_batch(io::stdin().lock(), size).map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(String::as_str)?;
    let key = std::path::absolute(path)?
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase();
    let bytes = frames
        .get(&key)
        .ok_or_else(|| format!("Missing WPF frame {key}"))?;
    Ok(image::load_from_memory_with_format(
        bytes,
        image::ImageFormat::Png,
    )?)
}
