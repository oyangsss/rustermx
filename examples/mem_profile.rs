//! Memory profile of the terminal engine: opens `N` terminals and streams a
//! large amount of output into each, printing the process memory as it
//! goes. Memory must level off once the scrollback limit is reached,
//! however much more output arrives.
//!
//! ```text
//! cargo run --release --example mem_profile -- [terminals] [scrollback] [megabytes per terminal]
//! ```
//! Defaults: 10 terminals, 10 000 lines of scrollback, 40 MB of output each.

use rustermx::terminal::emulator::Feeder;
use rustermx::terminal::session::TerminalSession;
use rustermx::utils::process_stats::{format_bytes, ProcessStats};
use std::time::Instant;

fn rss() -> u64 {
    let mut s = ProcessStats::default();
    s.refresh();
    s.rss_bytes.unwrap_or(0)
}

fn main() {
    let mut args = std::env::args().skip(1).map(|a| a.parse::<usize>().ok());
    let terminals = args.next().flatten().unwrap_or(10);
    let scrollback = args.next().flatten().unwrap_or(10_000);
    let megabytes = args.next().flatten().unwrap_or(40);

    let base = rss();
    println!("baseline: {}", format_bytes(base));
    let sessions: Vec<TerminalSession> = (0..terminals)
        .map(|_| TerminalSession::new(None, scrollback))
        .collect();
    println!(
        "{terminals} empty terminals: {} (+{})",
        format_bytes(rss()),
        format_bytes(rss().saturating_sub(base))
    );

    // A realistic, colourful line (~110 bytes with escape sequences).
    let mut chunk = Vec::new();
    for i in 0..1000 {
        chunk.extend_from_slice(
            format!(
                "\x1b[32m{i:05}\x1b[0m drwxr-xr-x 2 user staff 4096 Dec 21 10:{:02} \x1b[1;34msome-directory-name-{i}\x1b[0m\r\n",
                i % 60
            )
            .as_bytes(),
        );
    }
    let rounds = (megabytes * 1024 * 1024) / chunk.len();
    let started = Instant::now();
    let mut feeders: Vec<Feeder> = (0..terminals).map(|_| Feeder::default()).collect();
    for step in 1..=4 {
        for (s, f) in sessions.iter().zip(feeders.iter_mut()) {
            for _ in 0..rounds / 4 {
                f.feed(&s.term, &chunk);
            }
        }
        println!(
            "after {:>3} MB of output per terminal: {} (+{})",
            megabytes * step / 4,
            format_bytes(rss()),
            format_bytes(rss().saturating_sub(base))
        );
    }
    let total = (rounds * chunk.len() * terminals) as f64 / (1024.0 * 1024.0);
    let secs = started.elapsed().as_secs_f64();
    println!(
        "parsed {total:.0} MB in {secs:.1} s ({:.0} MB/s)",
        total / secs.max(0.001)
    );
    drop(sessions);
    println!("after closing all terminals: {}", format_bytes(rss()));
}
