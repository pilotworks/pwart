use std::{
    fs,
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use pwart_testing::Random;

use crate::{coverage::Coverage, memory, targets::Target};

/// Input that needs more memory is reported.
const MAX_MEMORY: usize = 1 << 30;

/// Input that made something go wrong, and what.
pub struct Failure {
    pub input: Vec<u8>,
    pub reason: String,
}

/// Where failures are saved. A regular test runs everything in there.
pub fn failure_directory(target: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("failures")
        .join(target)
}

pub fn save(target: &str, input: &[u8]) -> std::io::Result<PathBuf> {
    // FNV-1a: only has to be different for each input.
    let hash = input.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    });
    let path = failure_directory(target).join(format!("{hash:016x}"));
    fs::create_dir_all(failure_directory(target))?;
    fs::write(&path, input)?;
    Ok(path)
}

/// Runs one input. An error says what went wrong.
pub fn run(target: &Target, input: &[u8]) -> Result<(), String> {
    let before = memory::reset_peak();
    let started = Instant::now();
    let result = panic::catch_unwind(AssertUnwindSafe(|| (target.run)(input)));
    if let Err(payload) = result {
        let text = payload.downcast_ref::<String>().map(String::as_str);
        let text = text.or_else(|| payload.downcast_ref::<&str>().copied());
        return Err(format!("panicked: {}", text.unwrap_or("?")));
    }
    let (used, time) = (memory::peak().saturating_sub(before), started.elapsed());
    if used > MAX_MEMORY {
        return Err(format!("used {} MB", used >> 20));
    }
    if time > Duration::from_secs(target.max_time) {
        return Err(format!("took {time:?}"));
    }
    Ok(())
}

/// Looks for failures until one is found or the time is up.
pub fn search(target: &Target, time: Duration, seed: u64) -> Option<Failure> {
    let mut coverage = Coverage::new();
    if coverage.is_none() {
        eprintln!("compiled without counters, so this only tries random input");
    }
    let current = watch(target);
    let mut random = Random::new(seed);
    let mut corpus: Vec<Vec<u8>> = (target.seeds)();
    corpus.push(Vec::new());
    let mut try_input = |input: &[u8]| {
        let start = |input: &[u8]| (Instant::now(), input.to_vec());
        *current.lock().unwrap_or_else(PoisonError::into_inner) = Some(start(input));
        if let Some(coverage) = &coverage {
            coverage.reset();
        }
        let result = run(target, input);
        let is_new = coverage.as_mut().is_some_and(Coverage::is_new);
        *current.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let reached = coverage.as_ref().map(Coverage::reached);
        (result, is_new, reached.unwrap_or_default())
    };

    for input in &corpus {
        if let (Err(reason), ..) = try_input(input) {
            let input = input.clone();
            return Some(Failure { input, reason });
        }
    }
    let (started, mut last_report) = (Instant::now(), Instant::now());
    let mut count = 0_u64;
    let mut reached = (0, 0);
    while started.elapsed() < time {
        count += 1;
        // Recent finds are closer to code that nobody has reached yet.
        let recent = corpus.len().min(16);
        let index = if random.one_in(2) {
            corpus.len() - 1 - below(&mut random, recent)
        } else {
            below(&mut random, corpus.len())
        };
        let mut input = corpus[index].clone();
        for _ in 0..=below(&mut random, 4) {
            let other = below(&mut random, corpus.len());
            mutate(&mut input, &corpus[other], &mut random, target.max_size);
        }
        let begun = Instant::now();
        let (result, is_new, now_reached) = try_input(&input);
        let is_fast = begun.elapsed() < Duration::from_millis(50);
        reached = now_reached;
        if let Err(reason) = result {
            let input = shrink(input, |smaller| try_input(smaller).0.is_err());
            return Some(Failure { input, reason });
        }
        // Variants of slow input are slow as well, and would use up all the time.
        if is_new && is_fast {
            corpus.push(input);
        }
        if last_report.elapsed() > Duration::from_secs(10) {
            last_report = Instant::now();
            eprintln!(
                "{}: {count} tries, {} kept, {} of {} branches",
                target.name,
                corpus.len(),
                reached.0,
                reached.1
            );
        }
    }
    eprintln!(
        "{}: nothing found in {count} tries, {} kept, {} of {} branches",
        target.name,
        corpus.len(),
        reached.0,
        reached.1
    );
    None
}

fn below(random: &mut Random, limit: usize) -> usize {
    (random.next_u64() % limit.max(1) as u64) as usize
}

/// Makes one change.
fn mutate(input: &mut Vec<u8>, other: &[u8], random: &mut Random, max_size: usize) {
    /// Numbers at the limits of their type, where mistakes are likely.
    const NUMBERS: [u32; 10] = [
        0,
        1,
        0x7f,
        0x80,
        0xff,
        0x7fff,
        0x8000,
        0xffff,
        0x7fff_ffff,
        0xffff_ffff,
    ];
    let at = below(random, input.len() + 1);
    let length = 1 + below(random, 8);
    match below(random, 8) {
        0 => {
            if let Some(byte) = input.get_mut(at) {
                *byte ^= 1 << below(random, 8);
            }
        }
        1 => {
            if let Some(byte) = input.get_mut(at) {
                *byte = random.next_u64() as u8;
            }
        }
        2 => {
            if let Some(byte) = input.get_mut(at) {
                *byte = byte.wrapping_add([1, 255, 4, 252][below(random, 4)]);
            }
        }
        // Fonts store numbers with the highest byte first.
        3 => {
            let bytes = NUMBERS[below(random, NUMBERS.len())].to_be_bytes();
            let bytes = &bytes[[0, 2, 3][below(random, 3)]..];
            if let Some(place) = input.get_mut(at..at + bytes.len()) {
                place.copy_from_slice(bytes);
            }
        }
        4 => {
            let end = (at + length).min(input.len());
            input.drain(at.min(end)..end);
        }
        5 => {
            let new: Vec<u8> = (0..length).map(|_| random.next_u64() as u8).collect();
            input.splice(at..at, new);
        }
        // Something that worked elsewhere, or once more what is already here.
        kind => {
            let source = if kind == 6 { other } else { &input.clone() };
            let start = below(random, source.len());
            let end = (start + 4 * length).min(source.len());
            let part = source[start..end].to_vec();
            if random.one_in(2) {
                input.splice(at..at, part);
            } else if let Some(place) = input.get_mut(at..at + part.len()) {
                place.copy_from_slice(&part);
            }
        }
    }
    input.truncate(max_size);
}

/// Removes everything that is not needed for the failure, which makes it much easier to
/// understand.
fn shrink(mut input: Vec<u8>, mut fails: impl FnMut(&[u8]) -> bool) -> Vec<u8> {
    let started = Instant::now();
    let mut size = input.len().div_ceil(2);
    while size > 0 && started.elapsed() < Duration::from_secs(20) {
        let mut start = 0;
        while start < input.len() && started.elapsed() < Duration::from_secs(20) {
            let end = (start + size).min(input.len());
            let mut smaller = input.clone();
            smaller.drain(start..end);
            if fails(&smaller) {
                input = smaller;
            } else {
                start = end;
            }
        }
        size /= 2;
    }
    input
}

type Current = Arc<Mutex<Option<(Instant, Vec<u8>)>>>;

/// Ends the program if an input never finishes, after saving it. Nothing else can stop a
/// loop without an end.
fn watch(target: &Target) -> Current {
    let (name, max_time) = (target.name, Duration::from_secs(4 * target.max_time));
    let current = Current::default();
    let watched = current.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let guard = watched.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((started, input)) = &*guard
                && started.elapsed() > max_time
            {
                let path = save(name, input);
                eprintln!("{name}: takes forever, saved as {path:?}");
                std::process::exit(1);
            }
        }
    });
    current
}
