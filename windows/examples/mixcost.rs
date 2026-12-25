//! What studying two songs for a mix costs. `mixcost <song> <song>`

use std::time::Instant;

fn processor() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let fields: Vec<&str> = stat.rsplit(')').next().unwrap().split_whitespace().collect();
    (fields[11].parse::<f64>().unwrap() + fields[12].parse::<f64>().unwrap()) / 100.0
}

fn main() {
    let songs: Vec<String> = std::env::args().skip(1).collect();
    let (done, wait) = std::sync::mpsc::channel();
    bitchord::models::prepare(move || drop(done.send(())));
    let _ = wait.recv();
    println!("models ready: {}", bitchord::models::ready());
    let engine = native_core::PlayerEngine::new();
    engine.set_automix_thread_cap(Some(2));
    engine.set_analysis_paced(true);
    for tier in ["BALANCED", "EFFICIENT"] {
        engine.set_automix_performance(tier.into());
        let (at, before) = (Instant::now(), processor());
        let plan = engine.plan_automix(
            songs[0].clone(), songs[1].clone(), "a".into(), "b".into(), false, 0.0, 200.0, 200.0, None, None, true,
        );
        let (seconds, used) = (at.elapsed().as_secs_f64(), processor() - before);
        println!("{tier}: {:?} fade {:.1}s rate {:.3} | {seconds:.1}s, {used:.1}s of processor, {:.0}% of one core", plan.style, plan.fade_seconds, plan.playback_rate, used / seconds * 100.0);
    }
}
