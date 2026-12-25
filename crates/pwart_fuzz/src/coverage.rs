//! Knows which parts of the program ran.
//!
//! LLVM can add a counter to every branch, for tools like libFuzzer. It calls a function
//! with a certain name for each group of counters when the program starts. That is all
//! there is to it, so no other tool is needed. See
//! <https://clang.llvm.org/docs/SanitizerCoverage.html>.

use std::sync::{Mutex, PoisonError};

/// Flags for `rustc` that add the counters.
pub const RUSTFLAGS: &str = "-Cpasses=sancov-module \
    -Cllvm-args=-sanitizer-coverage-level=3 \
    -Cllvm-args=-sanitizer-coverage-inline-8bit-counters";

/// Address and length of each group.
static GROUPS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Called by code that LLVM generates, before `main`.
// SAFETY: LLVM expects a function with this name and signature, and nothing else has it.
#[unsafe(no_mangle)]
extern "C" fn __sanitizer_cov_8bit_counters_init(start: *mut u8, end: *mut u8) {
    let group = (start as usize, end as usize - start as usize);
    let mut groups = GROUPS.lock().unwrap_or_else(PoisonError::into_inner);
    // Every compiled part calls this, but parts can share their counters.
    if !groups.contains(&group) {
        groups.push(group);
    }
}

pub struct Coverage {
    groups: Vec<(usize, usize)>,
    /// For each counter, the rough numbers that it had so far, as bits.
    seen: Vec<u8>,
}

impl Coverage {
    /// `None` if the program was compiled without counters.
    pub fn new() -> Option<Self> {
        let groups = GROUPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let count = groups.iter().map(|(_, length)| length).sum();
        (count > 0).then(|| Self {
            groups,
            seen: vec![0; count],
        })
    }

    pub fn reset(&self) {
        self.for_each(|_, _| ());
    }

    /// Whether anything new happened since `reset`. Remembers it.
    pub fn is_new(&mut self) -> bool {
        let mut seen = std::mem::take(&mut self.seen);
        let mut found = false;
        self.for_each(|index, count| {
            let bit = 1 << bucket(count);
            found |= seen[index] & bit == 0;
            seen[index] |= bit;
        });
        self.seen = seen;
        found
    }

    /// Branches that ran at least once, and how many there are.
    pub fn reached(&self) -> (usize, usize) {
        let reached = self.seen.iter().filter(|bits| **bits != 0).count();
        (reached, self.seen.len())
    }

    /// Visits counters that are not zero, and sets them to zero.
    fn for_each(&self, mut visit: impl FnMut(usize, u8)) {
        const BLOCK: usize = 16;
        let mut first = 0;
        for (start, length) in &self.groups {
            for block in (0..*length).step_by(BLOCK) {
                let count = BLOCK.min(length - block);
                let counters = (start + block) as *mut u8;
                // SAFETY: LLVM gave us this range, and it exists as long as the program.
                // Counters are bytes, so all of them are aligned. Only this thread runs
                // code with counters that matter, and none of it runs during the copy.
                let values = unsafe {
                    let mut values = [0_u8; BLOCK];
                    counters.copy_to_nonoverlapping(values.as_mut_ptr(), count);
                    values
                };
                // Nearly always, so this is what has to be fast.
                if values == [0; BLOCK] {
                    continue;
                }
                // SAFETY: as above.
                unsafe { counters.write_bytes(0, count) };
                for (offset, value) in values.into_iter().enumerate() {
                    if value != 0 {
                        visit(first + block + offset, value);
                    }
                }
            }
            first += length;
        }
    }
}

/// Running twice or 100 times matters, but 100 or 101 times does not. Without this,
/// every loop would make endless amounts of input look new.
fn bucket(count: u8) -> u32 {
    match count {
        0..=3 => u32::from(count.saturating_sub(1)),
        4..=7 => 3,
        8..=15 => 4,
        16..=31 => 5,
        32..=127 => 6,
        _ => 7,
    }
}
