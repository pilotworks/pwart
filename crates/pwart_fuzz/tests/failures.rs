//! Runs everything that the fuzzer ever found, so that nothing comes back.

use pwart_fuzz::{engine::failure_directory, targets};
use pwart_testing::Random;

#[test]
fn old_failures_stay_fixed() {
    for target in targets::ALL {
        let Ok(entries) = std::fs::read_dir(failure_directory(target.name)) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            println!("{}", path.display());
            (target.run)(&std::fs::read(&path).unwrap());
        }
    }
}

/// The fuzzer itself does not run in CI. This at least keeps the targets working.
#[test]
fn seeds_and_random_input_work() {
    for target in targets::ALL {
        for seed in (target.seeds)() {
            (target.run)(&seed);
        }
        let mut random = Random::new(5);
        for size in 0..100 {
            let input: Vec<u8> = (0..size).map(|_| random.next_u64() as u8).collect();
            (target.run)(&input);
        }
    }
}
