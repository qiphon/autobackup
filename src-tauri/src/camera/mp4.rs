//! One self-contained ISO BMFF video track. Retina supplies avc1/hvc1 and
//! length-prefixed access units, so recording needs no decoder or transcoder.
use std::{
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
};

const HEADER: u32 = 64 * 1024;
const SCALE: u32 = 10_000; // 100 µs ticks
const MAX_GAP: u64 = 10_000_000;
const MAX_SAMPLES: usize = 16_384; // duration and signed offsets fit i32 even at MAX_GAP
const WRITE_ERROR: &str = "无法写入录像，请检查本机剩余空间。";
const INVALID: &str = "摄像头视频格式不适合录制，请尝试 H.264 子码流。";

struct Sample {
    pts_us: i64,
    size: u32,
    key: bool,
}

pub(super) struct Muxer {
    file: BufWriter<File>,
    entry: Vec<u8>,
    samples: Vec<Sample>,
    bytes: u32,
}

impl Muxer {
    pub(super) fn new(mut file: File, entry: Vec<u8>) -> Result<Self, String> {
        // Width/height are at offsets 32/34 of the visual sample entry.
        if !(95..=1024 * 1024).contains(&entry.len())
            || entry[..4] != (entry.len() as u32).to_be_bytes()
            || entry[32..34] == [0, 0]
            || entry[34..36] == [0, 0]
            || !matches!(
                (&entry[4..8], &entry[90..94]),
                (b"avc1", b"avcC") | (b"hvc1", b"hvcC")
            )
            || entry[94] != 1
        {
            return Err(INVALID.into());
        }
        file.set_len(0)
            .and_then(|_| file.seek(SeekFrom::Start(u64::from(HEADER) + 8)))
            .map_err(|_| WRITE_ERROR)?;
        Ok(Self {
            file: BufWriter::with_capacity(64 * 1024, file),
            entry,
            samples: Vec::new(),
            bytes: 0,
        })
    }

    pub(super) fn push(&mut self, pts_us: i64, key: bool, data: &[u8]) -> Result<(), String> {
        if (self.samples.is_empty() && !key) || data.is_empty() || self.samples.len() >= MAX_SAMPLES
        {
            return Err(INVALID.into());
        }
        let mut rest = data;
        while !rest.is_empty() {
            let len = u32::from_be_bytes(*rest.first_chunk::<4>().ok_or(INVALID)?) as usize;
            if len == 0 || len > rest.len() - 4 {
                return Err(INVALID.into());
            }
            rest = &rest[4 + len..];
        }
        let size = u32::try_from(data.len()).map_err(|_| INVALID)?;
        self.bytes = self
            .bytes
            .checked_add(size)
            .filter(|&v| v <= u32::MAX - HEADER - 8)
            .ok_or(INVALID)?;
        self.file.write_all(data).map_err(|_| WRITE_ERROR)?;
        self.samples.push(Sample { pts_us, size, key });
        Ok(())
    }

    pub(super) fn finish(self) -> Result<File, String> {
        if self.samples.is_empty() {
            return Err("录像还没有收到关键帧。".into());
        }
        let mut file = self.file.into_inner().map_err(|_| WRITE_ERROR)?;
        let index = movie_index(&self.samples, &self.entry);
        let mut head = b"\0\0\0\x18ftypisom\0\0\x02\0isommp42".to_vec();
        // Reserve a sparse prefix for fast startup. If the index is unusually
        // large, append it instead of moving or buffering the video payload.
        if head.len() + index.len() + 8 <= HEADER as usize {
            head.extend(index);
        } else {
            file.write_all(&index).map_err(|_| WRITE_ERROR)?;
        }
        let free = HEADER - head.len() as u32;
        head.extend(free.to_be_bytes());
        head.extend(b"free");
        file.rewind()
            .and_then(|_| file.write_all(&head))
            .and_then(|_| file.seek(SeekFrom::Start(HEADER.into())))
            .and_then(|_| file.write_all(&(self.bytes + 8).to_be_bytes()))
            .and_then(|_| file.write_all(b"mdat"))
            .and_then(|_| file.rewind())
            .map_err(|_| WRITE_ERROR)?;
        Ok(file)
    }
}

// RTP supplies presentation times in decode order. Give the decoder the
// sorted display timeline and store each B-frame's signed offset in ctts.
// A clock reset or a new random access point starts a fresh reorder group.
fn timing(samples: &[Sample]) -> (Vec<u32>, Vec<i32>) {
    let mut order: Vec<_> = (0..samples.len()).collect();
    let mut start = 0;
    for i in 1..=samples.len() {
        if i == samples.len()
            || samples[i].key
            || samples[i].pts_us.abs_diff(samples[i - 1].pts_us) > MAX_GAP
        {
            order[start..i].sort_by_key(|&n| samples[n].pts_us);
            start = i;
        }
    }
    let mut deltas = Vec::with_capacity(samples.len());
    let mut offsets = vec![0; samples.len()];
    let mut tick = 0i32;
    let mut step = SCALE / 25;
    for (i, &display) in order.iter().enumerate() {
        offsets[display] += tick;
        offsets[i] -= tick;
        if let Some(&next) = order.get(i + 1) {
            let now = samples[display].pts_us;
            let then = samples[next].pts_us;
            if then > now && then.abs_diff(now) <= MAX_GAP {
                step = (then.div_euclid(100) - now.div_euclid(100)).max(1) as u32;
            }
        }
        deltas.push(step);
        tick += step as i32;
    }
    (deltas, offsets)
}

fn words(out: &mut Vec<u8>, values: impl IntoIterator<Item = u32>) {
    out.extend(values.into_iter().flat_map(u32::to_be_bytes));
}

fn atom(out: &mut Vec<u8>, tag: &[u8; 4], append: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    words(out, [0]);
    out.extend(tag);
    append(out);
    let size = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

fn runs<T: PartialEq + Copy + Into<i64>>(out: &mut Vec<u8>, version: u32, data: &[T]) {
    let groups = data.chunk_by(|a, b| a == b);
    words(out, [version << 24, groups.clone().count() as u32]);
    for group in groups {
        words(out, [group.len() as u32, group[0].into() as u32]);
    }
}

fn movie_index(samples: &[Sample], entry: &[u8]) -> Vec<u8> {
    const IDENTITY: [u32; 9] = [1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30];
    let dimensions = |n| u32::from_be_bytes([entry[n], entry[n + 1], 0, 0]);
    let (deltas, offsets) = timing(samples);
    let duration = deltas.iter().sum();
    let mut index = Vec::new();
    atom(&mut index, b"moov", |b| {
        atom(b, b"mvhd", |b| {
            words(b, [0, 0, 0, SCALE, duration, 1 << 16, 1 << 24, 0, 0]);
            words(b, IDENTITY);
            words(b, [0, 0, 0, 0, 0, 0, 2]);
        });
        atom(b, b"trak", |b| {
            atom(b, b"tkhd", |b| {
                words(b, [3, 0, 0, 1, 0, duration, 0, 0, 0, 0]);
                words(b, IDENTITY);
                words(b, [dimensions(32), dimensions(34)]);
            });
            atom(b, b"mdia", |b| {
                atom(b, b"mdhd", |b| {
                    words(b, [0, 0, 0, SCALE, duration, 0x55c40000])
                }); // und
                atom(b, b"hdlr", |b| {
                    words(b, [0, 0]);
                    b.extend(b"vide");
                    words(b, [0, 0, 0]);
                    b.extend(b"Video\0");
                });
                atom(b, b"minf", |b| {
                    atom(b, b"vmhd", |b| words(b, [1, 0, 0]));
                    atom(b, b"dinf", |b| {
                        atom(b, b"dref", |b| {
                            words(b, [0, 1]);
                            atom(b, b"url ", |b| words(b, [1]));
                        })
                    });
                    atom(b, b"stbl", |b| {
                        sample_table(b, samples, entry, &deltas, &offsets)
                    });
                });
            });
        });
    });
    index
}

fn sample_table(
    b: &mut Vec<u8>,
    samples: &[Sample],
    entry: &[u8],
    deltas: &[u32],
    offsets: &[i32],
) {
    let n = samples.len() as u32;
    atom(b, b"stsd", |b| {
        words(b, [0, 1]);
        b.extend(entry)
    });
    atom(b, b"stts", |b| runs(b, 0, deltas));
    if offsets.iter().any(|d| *d != 0) {
        atom(b, b"ctts", |b| runs(b, 1, offsets));
    }
    atom(b, b"stss", |b| {
        words(b, [0, samples.iter().filter(|s| s.key).count() as u32]);
        words(
            b,
            samples
                .iter()
                .enumerate()
                .filter(|(_, s)| s.key)
                .map(|(i, _)| i as u32 + 1),
        );
    });
    // The single track is one contiguous chunk.
    atom(b, b"stsc", |b| words(b, [0, 1, 1, n, 1]));
    atom(b, b"stsz", |b| {
        words(b, [0, 0, n]);
        words(b, samples.iter().map(|s| s.size));
    });
    atom(b, b"stco", |b| words(b, [0, 1, HEADER + 8]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn entry() -> Vec<u8> {
        let mut bytes = vec![0; 86];
        bytes[4..8].copy_from_slice(b"avc1");
        bytes[32..36].copy_from_slice(&[0, 64, 0, 48]);
        bytes.extend(b"\0\0\0\x0favcC\x01\x42\0\x0A\xFF\xE0\0");
        let size = bytes.len() as u32;
        bytes[..4].copy_from_slice(&size.to_be_bytes());
        bytes
    }

    const FRAME: &[u8] = &[0, 0, 0, 2, 0x65, 3];

    fn movie(pts: &[i64]) -> Vec<u8> {
        let mut mux = Muxer::new(tempfile::tempfile().unwrap(), entry()).unwrap();
        for (n, &timestamp) in pts.iter().enumerate() {
            mux.push(timestamp, n % 4 == 0, FRAME).unwrap();
        }
        let mut bytes = Vec::new();
        mux.finish().unwrap().read_to_end(&mut bytes).unwrap();
        bytes
    }

    fn field(file: &[u8], tag: &[u8; 4], n: usize) -> u32 {
        let index = file.windows(4).position(|t| t == tag).unwrap() + 4 + n * 4;
        u32::from_be_bytes(file[index..index + 4].try_into().unwrap())
    }

    #[test]
    fn seekable_index_before_untouched_samples() {
        let data = movie(&[-40_000, 0, 40_000, 80_000, 120_000]);
        assert_eq!(&data[4..8], b"ftyp");
        let first = field(&data, b"stco", 2) as usize;
        assert!(data[..first].windows(4).any(|w| w == b"moov"));
        assert_eq!(&data[first - 4..first], b"mdat");
        assert_eq!(&data[first..], FRAME.repeat(5));
        assert_eq!(field(&data, b"stss", 1), 2);
        assert_eq!(field(&data, b"stss", 3), 5);
        assert_eq!(field(&data, b"stsz", 2), 5);
        assert_eq!(field(&data, b"mvhd", 4), field(&data, b"mvhd", 3) / 5);
    }

    #[test]
    fn reordered_frames_have_presentation_offsets() {
        let data = movie(&[0, 120_000, 40_000, 80_000]);
        let delta = field(&data, b"mvhd", 3) / 25;
        assert_eq!(field(&data, b"ctts", 0), 1 << 24);
        assert_eq!(field(&data, b"ctts", 5), 2 * delta);
        assert_eq!(field(&data, b"ctts", 7) as i32, -(delta as i32));
    }

    #[test]
    fn short_clip_and_broken_clock_have_finite_positive_durations() {
        for moments in [&[0][..], &[i64::MIN, i64::MIN, i64::MAX][..]] {
            let data = movie(moments);
            assert!((1..field(&data, b"mvhd", 3)).contains(&field(&data, b"mvhd", 4)));
        }
    }

    #[test]
    fn oversized_index_goes_after_the_media_without_overwriting_it() {
        let data = movie(&vec![123; 14_000]);
        let first = field(&data, b"stco", 2) as usize;
        let end = first + 14_000 * FRAME.len();
        assert_eq!(&data[first..end], FRAME.repeat(14_000));
        assert_eq!(&data[end + 4..end + 8], b"moov");
    }

    #[test]
    fn malformed_clip_cannot_be_finalized() {
        assert!(Muxer::new(tempfile::tempfile().unwrap(), vec![0; 10]).is_err());
        let mut mux = Muxer::new(tempfile::tempfile().unwrap(), entry()).unwrap();
        assert!(mux.push(0, false, FRAME).is_err());
        assert!(mux.push(0, true, &FRAME[..5]).is_err());
        assert!(mux.finish().is_err());
    }
}
