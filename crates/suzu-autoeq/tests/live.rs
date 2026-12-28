//! Checks against the real AutoEq. They need the internet, so they only run
//! when asked: `cargo test -p suzu-autoeq --release -- --ignored --nocapture`

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use suzu_autoeq::{Client, Query};

#[test]
#[ignore = "needs the internet"]
fn the_live_index_and_fifty_presets() {
    let cache = std::env::temp_dir().join(format!("suzu-live-{}", std::process::id()));
    let client = Client::new(cache.clone());
    let index = client.index(true).unwrap().index;
    println!(
        "{} models, {} measurements",
        index.models.len(),
        index.measurements()
    );
    assert_eq!(index.skipped, Vec::<String>::new());
    assert!(index.measurements() > 8_000);

    let first = |text: &str| index.models[Query::new(text).run(&index)[0]].name.clone();
    assert_eq!(first("wan er sg"), "TANGZU Wan'er S.G");
    assert_eq!(first("kiwi ke4"), "Kiwi Ears KE4");
    let mut slowest = 0.0_f64;
    for text in [
        "",
        "w",
        "wa",
        "wan",
        "wan er sg",
        "e",
        "s 1",
        "kiwi ke4",
        "zzzz",
    ] {
        let start = Instant::now();
        let count = Query::new(text).run(&index).len();
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        slowest = slowest.max(ms);
        println!("{text:?}: {count} in {ms:.2} ms");
    }
    println!("slowest search {slowest:.2} ms");

    // A different fifty every time, from a printed seed.
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    println!("seed {seed}");
    let mut random = seed;
    let all: Vec<_> = index
        .models
        .iter()
        .flat_map(|m| m.measurements.iter().map(move |x| (&m.name, x)))
        .collect();
    let picks: Vec<_> = (0..50)
        .map(|_| {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            all[(random >> 33) as usize % all.len()]
        })
        .collect();
    // A few at a time, to be quick but polite.
    let problems: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = picks
            .chunks(10)
            .map(|picks| {
                let client = &client;
                scope.spawn(move || {
                    let mut problems = Vec::new();
                    for (name, measurement) in picks {
                        match client.preset(measurement) {
                            Ok(text) => {
                                let import = suzu_core::import(&text);
                                println!(
                                    "{} bands, preamp {:?}: {name} by {}",
                                    import.bands.len(),
                                    import.preamp_db,
                                    measurement.measurer
                                );
                                if !import.skipped.is_empty()
                                    || import.bands.is_empty()
                                    || import.preamp_db.is_none()
                                {
                                    problems.push(format!("{name}: {:?}", import.skipped));
                                }
                            }
                            Err(error) => problems.push(format!("{name}: {error}")),
                        }
                    }
                    problems
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    });
    std::fs::remove_dir_all(&cache).unwrap();
    assert_eq!(problems, Vec::<String>::new());
}
