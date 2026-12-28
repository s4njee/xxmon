//! One bounded worker per backend. Deadlines isolate slow readers; no worker is spawned per tick.
use crate::{
    model::{SCHEMA, SensorFrame, SensorId, SensorTree},
    units::Quantity,
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(1);
pub const HISTORY: Duration = Duration::from_secs(600);
pub trait Backend: Send + 'static {
    fn sample(&mut self) -> Result<SensorTree, String>;
}
pub struct BackendSpec {
    pub name: String,
    pub budget: Duration,
    pub create: Box<dyn FnOnce() -> Box<dyn Backend> + Send>,
}
impl BackendSpec {
    pub fn new(
        name: impl Into<String>,
        budget: Duration,
        create: impl FnOnce() -> Box<dyn Backend> + Send + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            budget,
            create: Box::new(create),
        }
    }
}
#[derive(Default)]
struct Stats {
    count: u64,
    min: Option<Quantity>,
    max: Option<Quantity>,
    mean: Option<Quantity>,
    history: VecDeque<(u64, Option<Quantity>)>,
}
pub struct Tracker {
    stats: HashMap<SensorId, Stats>,
    capacity: usize,
}
impl Tracker {
    pub fn new(interval: Duration) -> Result<Self, String> {
        validate_interval(interval)?;
        Ok(Self {
            stats: HashMap::new(),
            capacity: (HISTORY.as_nanos() / interval.as_nanos()) as usize,
        })
    }
    pub fn reset(&mut self) {
        self.stats.clear();
    }
    pub fn history(&self, id: &SensorId) -> Option<&VecDeque<(u64, Option<Quantity>)>> {
        self.stats.get(id).map(|s| &s.history)
    }
    pub fn apply(&mut self, tree: &mut SensorTree, at: u64) {
        for sensor in tree.sensors_mut() {
            let state = self.stats.entry(sensor.id.clone()).or_default();
            let value = sensor
                .value
                .get()
                .copied()
                .filter(|v| !sensor.stale && v.raw.is_finite() && v.unit == sensor.unit);
            if state.mean.is_some_and(|v| v.unit != sensor.unit) {
                *state = Stats::default();
            }
            if let Some(v) = value {
                state.count = state.count.saturating_add(1);
                state.min = Some(
                    state
                        .min
                        .map_or(v, |old| if old.raw < v.raw { old } else { v }),
                );
                state.max = Some(
                    state
                        .max
                        .map_or(v, |old| if old.raw > v.raw { old } else { v }),
                );
                state.mean = Some(Quantity {
                    raw: state.mean.map_or(v.raw, |old| {
                        old.raw + (v.raw - old.raw) / state.count as f64
                    }),
                    unit: v.unit,
                });
            }
            state.history.push_back((at, value));
            while state.history.len() > self.capacity
                || state
                    .history
                    .front()
                    .is_some_and(|(t, _)| at.saturating_sub(*t) >= HISTORY.as_millis() as u64)
            {
                state.history.pop_front();
            }
            sensor.min = state.min;
            sensor.max = state.max;
            sensor.avg = state.mean;
        }
    }
}
pub fn validate_interval(interval: Duration) -> Result<(), String> {
    if !(Duration::from_millis(250)..=Duration::from_secs(60)).contains(&interval) {
        Err("interval must be between 250 ms and 60 s".into())
    } else {
        Ok(())
    }
}
struct Worker {
    name: String,
    budget: Duration,
    tx: mpsc::SyncSender<()>,
    rx: mpsc::Receiver<(Instant, Result<SensorTree, String>)>,
    pending: Option<Instant>,
    last: SensorTree,
}
enum Command {
    Stop,
    Reset,
}
pub struct Sampler {
    tx: mpsc::Sender<Command>,
    handle: Option<thread::JoinHandle<()>>,
}
impl Sampler {
    pub fn start(
        specs: Vec<BackendSpec>,
        interval: Duration,
        mut callback: impl FnMut(SensorFrame) + Send + 'static,
    ) -> Result<Self, String> {
        validate_interval(interval)?;
        let mut names = std::collections::HashSet::new();
        if specs
            .iter()
            .any(|s| s.budget.is_zero() || s.budget > interval || !names.insert(s.name.clone()))
        {
            return Err("backend names must be unique and budgets within the interval".into());
        }
        let mut workers = Vec::new();
        for spec in specs {
            let (tx, requests) = mpsc::sync_channel(1);
            let (responses, rx) = mpsc::sync_channel(1);
            thread::Builder::new()
                .name(format!("xm-{}", spec.name))
                .spawn(move || {
                    // Native handles are created and remain on this worker.
                    let mut backend =
                        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(spec.create)) {
                            Ok(b) => b,
                            Err(_) => return,
                        };
                    while requests.recv().is_ok() {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            backend.sample()
                        }))
                        .unwrap_or_else(|_| Err("backend panicked".into()));
                        if responses.send((Instant::now(), result)).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            workers.push(Worker {
                name: spec.name,
                budget: spec.budget,
                tx,
                rx,
                pending: None,
                last: SensorTree::default(),
            });
        }
        let (tx, commands) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("xm-sampler".into())
            .spawn(move || {
                let origin = Instant::now();
                let mut tracker = Tracker::new(interval).unwrap();
                loop {
                    let began = Instant::now();
                    let mut errors = BTreeMap::new();
                    let mut tree = SensorTree::default();
                    for w in &mut workers {
                        // A late result is discarded. The next request establishes a fresh observation.
                        if w.pending.is_some() {
                            match w.rx.try_recv() {
                                Ok(_) | Err(mpsc::TryRecvError::Disconnected) => w.pending = None,
                                Err(mpsc::TryRecvError::Empty) => {}
                            }
                        }
                        if w.pending.is_none() && w.tx.try_send(()).is_ok() {
                            w.pending = Some(Instant::now());
                        }
                    }
                    for w in &mut workers {
                        let received = loop {
                            match commands.try_recv() {
                                Ok(Command::Stop) | Err(mpsc::TryRecvError::Disconnected) => return,
                                Ok(Command::Reset) => tracker.reset(),
                                Err(mpsc::TryRecvError::Empty) => {}
                            }
                            let remaining = w
                                .pending
                                .map(|at| w.budget.saturating_sub(at.elapsed()))
                                .unwrap_or_default();
                            match w.rx.recv_timeout(remaining.min(Duration::from_millis(10))) {
                                Err(mpsc::RecvTimeoutError::Timeout)
                                    if remaining > Duration::from_millis(10) =>
                                {
                                    continue;
                                }
                                result => break result,
                            }
                        };
                        match received {
                            Ok((finished, result)) => {
                                let on_time = w.pending.is_some_and(|at| {
                                    finished.saturating_duration_since(at) <= w.budget
                                });
                                w.pending = None;
                                if !on_time {
                                    errors.insert(
                                        w.name.clone(),
                                        "backend exceeded its time budget".into(),
                                    );
                                } else {
                                    match result {
                                        Ok(fresh) => w.last = fresh,
                                        Err(error) => {
                                            errors.insert(w.name.clone(), error);
                                        }
                                    }
                                }
                            }
                            Err(error) => {
                                errors.insert(w.name.clone(), error.to_string());
                            }
                        }
                        let mut current = w.last.clone();
                        if errors.contains_key(&w.name) {
                            for s in current.sensors_mut() {
                                s.stale = true;
                            }
                        }
                        tree.devices.extend(current.devices);
                    }
                    tracker.apply(&mut tree, origin.elapsed().as_millis() as u64);
                    callback(SensorFrame {
                        schema: SCHEMA,
                        elapsed_ms: origin.elapsed().as_millis() as u64,
                        tree,
                        errors,
                    });
                    let deadline = began + interval;
                    loop {
                        match commands
                            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        {
                            Ok(Command::Reset) => tracker.reset(),
                            Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tx,
            handle: Some(handle),
        })
    }
    pub fn reset(&self) {
        let _ = self.tx.send(Command::Reset);
    }
}
impl Drop for Sampler {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[derive(Default)]
pub struct CounterRate(Option<(Duration, u64)>);

impl CounterRate {
    /// Rates use monotonic elapsed time. Long gaps, missing data and reset counters
    /// establish a fresh baseline and produce an unavailable rate for this sample.
    pub fn update(
        &mut self,
        now: Duration,
        counter: Option<u64>,
        max_gap: Duration,
    ) -> Option<f64> {
        let previous = self.0.take();
        self.0 = counter.map(|value| (now, value));
        let (at, old) = previous?;
        let elapsed = now.checked_sub(at)?;
        if elapsed.is_zero() || elapsed > max_gap {
            return None;
        }
        Some(counter?.checked_sub(old)? as f64 / elapsed.as_secs_f64())
    }
}
