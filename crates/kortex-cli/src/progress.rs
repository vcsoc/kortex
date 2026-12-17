//! Live feedback for `kortex index`: a progress bar with the current phase and its numbers,
//! redrawn on one line when stderr is a terminal and plain phase lines when it is not.
use kortex_indexer::Event;
use std::{
    io::{IsTerminal, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

struct State {
    phase: &'static str,
    detail: String,
    done: usize,
    total: usize,
    phase_started: Instant,
    last_draw: Instant,
    last_plain: usize,
}

/// Share of the bar each phase covers: indexing alone, indexing plus the meaning index, or only
/// the meaning index (when `kortex view` builds it for an older index).
fn span(phase: &str, meaning: bool, only_meaning: bool) -> (f64, f64) {
    if only_meaning {
        return match phase {
            "terms" => (0.0, 15.0),
            "embed" => (15.0, 100.0),
            _ => (0.0, 0.0),
        };
    }
    let (lo, hi) = match phase {
        "discover" => (0.0, 6.0),
        "parse" => (6.0, 50.0),
        "resolve" => (50.0, 70.0),
        "verify" => (70.0, 73.0),
        "save" => (73.0, 88.0),
        "terms" => (88.0, 90.0),
        "embed" => (90.0, 100.0),
        "compact" => (99.0, 100.0),
        _ => (0.0, 0.0),
    };
    if meaning {
        (lo, hi)
    } else {
        (lo / 88.0 * 100.0, (hi / 88.0 * 100.0f64).min(100.0))
    }
}

pub struct Progress {
    state: Arc<Mutex<State>>,
    meaning: bool,
    only_meaning: bool,
    tty: bool,
    started: Instant,
    stop: Arc<AtomicBool>,
    ticker: Mutex<Option<JoinHandle<()>>>,
}

impl Progress {
    /// `meaning`: whether the search-by-meaning phases follow indexing (they share the bar).
    /// `only_meaning`: the bar covers just those phases (used when `kortex view` builds them).
    pub fn new(meaning: bool, only_meaning: bool) -> Arc<Self> {
        let tty = std::io::stderr().is_terminal();
        let now = Instant::now();
        let p = Arc::new(Self {
            state: Arc::new(Mutex::new(State {
                phase: "discover",
                detail: String::new(),
                done: 0,
                total: 0,
                phase_started: now,
                last_draw: now - Duration::from_secs(1),
                last_plain: 0,
            })),
            meaning,
            only_meaning,
            tty,
            started: now,
            stop: Arc::new(AtomicBool::new(false)),
            ticker: Mutex::new(None),
        });
        if tty {
            // Redraw a few times a second even when no event arrives (resolving has no steps),
            // so the elapsed time and spinner prove it is still working.
            let weak = Arc::downgrade(&p);
            let stop = p.stop.clone();
            let handle = std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(150));
                    match weak.upgrade() {
                        Some(p) => p.draw(true),
                        None => break,
                    }
                }
            });
            *p.ticker.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        }
        p
    }

    pub fn event(&self, event: Event) {
        match event {
            Event::Phase { phase, detail } => self.phase(phase, &detail),
            Event::Step { phase, done, total } => self.step(phase, done, total),
        }
    }

    pub fn phase(&self, phase: &'static str, detail: &str) {
        {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.phase = phase;
            s.detail = detail.to_owned();
            s.done = 0;
            s.total = 0;
            s.phase_started = Instant::now();
            s.last_plain = 0;
        }
        if self.tty {
            self.draw(false);
        } else {
            eprintln!("[{:>3}%] {detail}", self.percent());
        }
    }

    pub fn step(&self, phase: &'static str, done: usize, total: usize) {
        {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.phase = phase;
            s.done = done;
            s.total = total;
        }
        if self.tty {
            self.draw(false);
        } else {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if total > 0 && (done == total || done >= s.last_plain + 2000) && done != s.last_plain {
                s.last_plain = done;
                let line = format!(
                    "[{:>3}%] {} {done}/{total}",
                    Self::pct(&s, self.meaning, self.only_meaning),
                    s.detail.split(" (").next().unwrap_or("")
                );
                drop(s);
                eprintln!("{line}");
            }
        }
    }

    fn pct(s: &State, meaning: bool, only_meaning: bool) -> usize {
        let (lo, hi) = span(s.phase, meaning, only_meaning);
        let frac = if s.total > 0 {
            (s.done as f64 / s.total as f64).clamp(0.0, 1.0)
        } else {
            // No step counts (resolving, saving): creep towards the end of the phase over time, so the
            // bar visibly moves but never claims to be finished early.
            (1.0 - 1.0 / (1.0 + s.phase_started.elapsed().as_secs_f64() / 8.0)) * 0.9
        };
        (lo + (hi - lo) * frac).round().clamp(0.0, 100.0) as usize
    }
    fn percent(&self) -> usize {
        Self::pct(
            &self.state.lock().unwrap_or_else(|e| e.into_inner()),
            self.meaning,
            self.only_meaning,
        )
    }

    fn draw(&self, tick: bool) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !tick
            && s.last_draw.elapsed() < Duration::from_millis(60)
            && !(s.total > 0 && s.done == s.total)
        {
            return;
        }
        s.last_draw = Instant::now();
        let pct = Self::pct(&s, self.meaning, self.only_meaning);
        let width = 40usize;
        let filled = pct * width / 100;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(width - filled));
        let spin = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
            [(self.started.elapsed().as_millis() / 120) as usize % 10];
        let counts = if s.total > 0 && s.phase != "discover" {
            format!(" {}/{}", s.done, s.total)
        } else {
            String::new()
        };
        let secs = s.phase_started.elapsed().as_secs();
        let elapsed = if secs >= 2 {
            format!("  {secs}s")
        } else {
            String::new()
        };
        let cols = std::env::var("COLUMNS")
            .ok()
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(100);
        let room = cols.saturating_sub(width + 14).max(20);
        let mut text: String = s.detail.chars().take(room).collect();
        text.push_str(&counts);
        let line = format!("  {bar} {pct:>3}% {spin} {text}{elapsed}");
        let mut err = std::io::stderr().lock();
        let _ = write!(err, "\r\x1b[2K{line}");
        let _ = err.flush();
    }

    /// Stop redrawing and leave the cursor on a clean line.
    pub fn finish(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.ticker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
        if self.tty {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r\x1b[2K");
            let _ = err.flush();
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
