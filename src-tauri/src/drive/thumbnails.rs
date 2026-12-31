use baidu_netdisk::{DriveItem, Thumbnail, Tokens};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(120);

// Store compressed bytes only. A new directory listing is also a new file
// version boundary, even when an overwritten file keeps its id and size.
#[derive(Default)]
pub(super) struct Cache {
    session: Weak<Tokens>,
    directory: String,
    loaded: Option<Instant>,
    hints: HashMap<String, Thumbnail>,
    bytes: Images,
    generation: Arc<()>,
}

#[derive(Default)]
struct Images {
    rows: VecDeque<(u64, Vec<u8>, Instant)>,
    size: usize,
}

impl Images {
    fn take(&mut self, id: u64) -> Option<(Vec<u8>, Instant)> {
        let index = self.rows.iter().position(|entry| entry.0 == id)?;
        let (_, data, at) = self.rows.remove(index)?;
        self.size -= data.len();
        Some((data, at))
    }

    fn get(&mut self, id: u64) -> Option<Vec<u8>> {
        let (data, at) = self.take(id)?;
        if at.elapsed() >= TTL {
            return None;
        }
        self.size += data.len();
        self.rows.push_back((id, data.clone(), at));
        Some(data)
    }

    fn put(&mut self, id: u64, data: &[u8]) {
        self.take(id);
        if data.is_empty() || data.len() > MAX_BYTES {
            return;
        }
        while self.size + data.len() > MAX_BYTES || self.rows.len() >= 128 {
            let (_, bytes, _) = self.rows.pop_front().unwrap();
            self.size -= bytes.len();
        }
        self.size += data.len();
        self.rows.push_back((id, data.to_vec(), Instant::now()));
    }
}

impl Cache {
    pub fn page(
        &mut self,
        session: Weak<Tokens>,
        directory: String,
        offset: usize,
        items: &mut [DriveItem],
    ) {
        if offset == 0 || self.directory != directory || !self.session.ptr_eq(&session) {
            self.bytes = Images::default();
        }
        self.session = session;
        self.directory = directory;
        self.loaded = Some(Instant::now());
        self.generation = Arc::new(());
        self.hints.clear();
        for item in items {
            if let Ok(id) = item.id.parse() {
                self.bytes.take(id);
            }
            if let Some(hint) = item.thumbnail.take() {
                self.hints.insert(item.id.clone(), hint);
            }
        }
    }

    pub fn lookup(&mut self, tokens: &Arc<Tokens>, directory: &str, id: u64) -> Lookup {
        if self.directory != directory || !self.session.ptr_eq(&Arc::downgrade(tokens)) {
            return Lookup::default();
        }
        Lookup {
            cached: self.bytes.get(id),
            hint: self
                .loaded
                .filter(|at| at.elapsed() < TTL)
                .and_then(|_| self.hints.remove(&id.to_string())),
            generation: Arc::downgrade(&self.generation),
        }
    }

    pub fn store(&mut self, generation: &Weak<()>, id: u64, data: &[u8]) {
        if generation.ptr_eq(&Arc::downgrade(&self.generation)) && self.session.strong_count() > 0 {
            self.bytes.put(id, data);
        }
    }
}

#[derive(Default)]
pub(super) struct Lookup {
    pub cached: Option<Vec<u8>>,
    pub hint: Option<Thumbnail>,
    pub generation: Weak<()>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_scroll_reuses_compressed_images_but_respects_expiry_and_byte_budget() {
        let mut images = Images::default();
        let bytes = vec![7; 512 * 1024];
        let mut reads = 0;
        for _ in 0..3 {
            for id in 0..16 {
                if images.get(id).is_none() {
                    reads += 1;
                    images.put(id, &bytes);
                }
            }
        }
        assert_eq!(reads, 16);
        assert!(images.get(0).is_some());
        images.put(17, &bytes);
        assert_eq!(images.size, MAX_BYTES);
        assert!(images.get(1).is_none());
        assert!(images.get(0).is_some());
        images.rows.back_mut().unwrap().2 -= TTL;
        assert!(images.get(0).is_none());
    }
}
