//! Prints every animation clip that ship rigs declare, as JSON keyed by rig path. Used by import-ship-model.py.
//!
//! Build it inside a StarBreaker checkout (https://github.com/diogotr7/StarBreaker):
//!   cp scripts/dump-ship-clips.rs <StarBreaker>/crates/starbreaker-3d/examples/dump_clips.rs
//!   cargo build --release -p starbreaker-3d --example dump_clips
use starbreaker_3d::animation::extract_animations_for_skeleton_json;

fn main() {
    let mut args = std::env::args().skip(1);
    let p4k = starbreaker_p4k::MappedP4k::open(args.next().expect("Data.p4k path")).expect("open Data.p4k");
    let clips: serde_json::Map<_, _> = args
        .map(|rig| {
            let found = extract_animations_for_skeleton_json(&p4k, &rig, false).expect("read clips");
            (rig, found.unwrap_or_default())
        })
        .collect();
    println!("{}", serde_json::Value::Object(clips));
}
