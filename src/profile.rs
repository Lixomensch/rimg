use std::{
    cell::Cell,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

thread_local! {
    static JOB: Cell<Option<u64>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
pub struct Job(u64);

impl Job {
    pub fn new() -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        enabled().then(|| Self(NEXT.fetch_add(1, Ordering::Relaxed)))
    }

    pub fn log_start(self, name: &str) {
        eprintln!("rimg profile {name}_started job={}", self.0);
    }

    pub fn enter(self) -> JobScope {
        JobScope(JOB.replace(Some(self.0)))
    }
}

pub struct JobScope(Option<u64>);

impl Drop for JobScope {
    fn drop(&mut self) {
        JOB.set(self.0);
    }
}

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("RIMG_PROFILE").is_some_and(|value| value == "1"))
}

pub struct Stage {
    name: &'static str,
    started: Instant,
}

impl Stage {
    pub fn start(name: &'static str) -> Option<Self> {
        enabled().then(|| Self {
            name,
            started: Instant::now(),
        })
    }

    pub fn measure<T>(name: &'static str, operation: impl FnOnce() -> T) -> T {
        let _stage = Self::start(name);
        operation()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        log_elapsed(self.name, self.started);
    }
}

pub fn log_elapsed(name: &str, started: Instant) {
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    if let Some(job) = JOB.get() {
        eprintln!("rimg profile {name}_ms={elapsed:.3} job={job}");
    } else {
        eprintln!("rimg profile {name}_ms={elapsed:.3}");
    }
}

#[derive(Clone, Copy)]
pub struct GpuFrameTiming {
    pub acquire: Duration,
    pub submit: Duration,
    pub submitted_at: Instant,
}

#[derive(Default)]
pub struct FrameProfile {
    pending_input: Option<Instant>,
    frames: Vec<FrameSample>,
}

struct FrameSample {
    total: Duration,
    ui: Duration,
    acquire: Duration,
    submit: Duration,
    input_to_submit: Option<Duration>,
}

impl FrameProfile {
    pub fn input(&mut self, at: Instant) {
        self.pending_input.get_or_insert(at);
    }

    pub fn clear_input(&mut self) {
        self.pending_input = None;
    }

    pub fn record(&mut self, start: Instant, ui: Duration, gpu: GpuFrameTiming) {
        self.frames.push(FrameSample {
            total: start.elapsed(),
            ui,
            acquire: gpu.acquire,
            submit: gpu.submit,
            input_to_submit: self
                .pending_input
                .take()
                .map(|at| gpu.submitted_at.duration_since(at)),
        });
        if self.frames.len() == 120 {
            self.flush();
        }
    }

    pub fn flush(&mut self) {
        if self.frames.is_empty() {
            return;
        }
        eprintln!(
            "rimg profile frames={} over_16_67_ms={}",
            self.frames.len(),
            self.frames
                .iter()
                .filter(|sample| sample.total > Duration::from_secs_f64(1.0 / 60.0))
                .count(),
        );
        self.summarize("frame", |sample| Some(sample.total));
        self.summarize("ui", |sample| Some(sample.ui));
        self.summarize("acquire", |sample| Some(sample.acquire));
        self.summarize("submit", |sample| Some(sample.submit));
        self.summarize("input_to_submit", |sample| sample.input_to_submit);
        self.frames.clear();
    }

    fn summarize(&self, label: &str, metric: impl Fn(&FrameSample) -> Option<Duration>) {
        let mut samples: Vec<_> = self.frames.iter().filter_map(metric).collect();
        if samples.is_empty() {
            return;
        }
        samples.sort_unstable();
        let percentile =
            |p: usize| samples[(samples.len() * p).div_ceil(100) - 1].as_secs_f64() * 1000.0;
        eprintln!(
            "rimg profile {label}_samples={} p50_ms={:.3} p95_ms={:.3} p99_ms={:.3} max_ms={:.3}",
            samples.len(),
            percentile(50),
            percentile(95),
            percentile(99),
            percentile(100),
        );
    }
}

#[derive(Default)]
pub struct Transfers {
    pub base_bytes: usize,
    pub allocations: usize,
    pub hits: usize,
    pub upload_bytes: usize,
    pub peak_detail_bytes: usize,
    pub gif_frames: usize,
    pub gif_upload: Duration,
}

impl Drop for Transfers {
    fn drop(&mut self) {
        if self.base_bytes == 0 {
            return;
        }
        eprintln!(
            "rimg profile detail_allocations={} detail_hits={} detail_upload_bytes={} peak_photo_bytes={} gif_uploads={} gif_bytes={} gif_upload_ms={:.3}",
            self.allocations,
            self.hits,
            self.upload_bytes,
            self.base_bytes + self.peak_detail_bytes,
            self.gif_frames,
            self.gif_frames as u64 * self.base_bytes as u64,
            self.gif_upload.as_secs_f64() * 1000.0
        );
    }
}
