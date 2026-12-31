// A cursor is local to one peer link or one browser room. Attachments expire
// with their row, so a client that missed a whole window must replace its list.
use serde::Serialize;
use std::collections::VecDeque;

const LIMIT: usize = 100;

pub(crate) struct History<T> {
    pub revision: u64,
    pub rows: VecDeque<T>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            revision: 0,
            rows: VecDeque::new(),
        }
    }
}

#[derive(Serialize)]
pub struct Page<T> {
    pub revision: u64,
    pub reset: bool,
    pub items: Vec<T>,
}

impl<T: Clone> History<T> {
    pub fn push(&mut self, row: T) {
        if self.rows.len() == LIMIT {
            self.rows.pop_front();
        }
        self.rows.push_back(row);
        self.revision += 1;
    }

    pub fn page(&self, after: Option<u64>) -> Page<T> {
        let first = self.revision - self.rows.len() as u64;
        let cursor = after.filter(|n| (first..=self.revision).contains(n));
        let start = (cursor.unwrap_or(first) - first) as usize;
        Page {
            revision: self.revision,
            reset: cursor.is_none(),
            items: self.rows.range(start..).cloned().collect(),
        }
    }
}

#[test]
fn cursor_handles_duplicate_text_rollover_and_expired_clients() {
    let mut h = History::default();
    assert!(h.page(None).reset);
    h.push(42);
    h.push(42);
    assert_eq!(h.page(Some(1)).items, [42]);
    assert!(h.page(Some(2)).items.is_empty());
    for i in 0..100 {
        h.push(i);
    }
    assert_eq!(h.page(Some(101)).items, [99]);
    assert!(!h.page(Some(2)).reset);
    assert!(h.page(Some(1)).reset);
    assert!(h.page(Some(500)).reset);
    assert_eq!(h.page(None).items.len(), 100);
}
