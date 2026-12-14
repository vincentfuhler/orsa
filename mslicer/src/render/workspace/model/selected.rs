use std::range::Range;

#[derive(Default)]
pub struct Selected {
    ranges: Vec<[u32; 2]>,
}

impl Selected {
    /// Sortiert und ohne Überlappung (der Shader sucht binär).
    pub fn into_inner(mut self) -> Vec<[u32; 2]> {
        self.ranges.sort_by_key(|x| x[0]);
        let mut out: Vec<[u32; 2]> = Vec::with_capacity(self.ranges.len());
        for r in self.ranges {
            match out.last_mut() {
                Some(last) if r[0] <= last[1] => last[1] = last[1].max(r[1]),
                _ => out.push(r),
            }
        }
        out
    }

    pub fn set_selected(&mut self, idx: u32) {
        self.ranges.push([idx, idx + 1]);
    }

    pub fn set_selected_range(&mut self, range: Range<u32>) {
        self.ranges.push([range.start, range.end]);
    }
}
