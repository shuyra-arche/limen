use core::hint::black_box;
use guest::{Boot, bench};
use kernel::metal::chrono::treaty::Clock;

const WARMUP: usize = 1024;
const ITERATIONS: usize = 16_384;
const SAMPLES: usize = 9;

pub fn check(boot: Boot<'_>) {
    crate::machine::local(&boot, |clock| {
        assert_eq!(clock.processor(), boot.processor());
        measure(clock);
    });
}

fn measure(clock: &Clock) {
    for _ in 0..WARMUP {
        let _ = black_box(clock.sample().unwrap());
    }
    let mut elapsed = [0_u64; SAMPLES];
    for sample in &mut elapsed {
        *sample = bench::measure(clock, || {
            for _ in 0..ITERATIONS {
                let _ = black_box(clock.sample().unwrap());
            }
        });
    }

    bench::report(
        clock,
        &[bench::Series {
            name: "clock-sample",
            participants: 1,
            warmup_iterations: WARMUP,
            iterations: ITERATIONS,
            elapsed_ns: &elapsed,
        }],
    );
}
