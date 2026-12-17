//! Resident geometry work runs off the message thread; command-line callers stay synchronous.
use crate::{cli::Request, config::Config, desktop};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use windows_sys::Win32::{Foundation::*, UI::HiDpi::*};

thread_local! {static CANCELLATION: RefCell<Option<(Arc<Shared>,u64)>> = const {RefCell::new(None)};}
pub(crate) fn check_cancelled() -> Result<(), String> {
    if CANCELLATION.with_borrow(|c| {
        c.as_ref().is_some_and(|(s, id)| {
            s.generation.load(Ordering::Acquire) != *id || s.stopped.load(Ordering::Acquire)
        })
    }) {
        Err("Operation canceled / 操作已取消".into())
    } else {
        Ok(())
    }
}
enum Work {
    Apply {
        hwnd: usize,
        request: Request,
        cfg: Config,
        path: PathBuf,
        point: (i32, i32),
    },
    Drag {
        hwnd: usize,
        origin: (i32, i32),
        resize: bool,
        cfg: Config,
    },
}
#[derive(Clone, Copy)]
struct Motion {
    id: u64,
    point: (i32, i32),
    finished: bool,
}
#[derive(Default)]
struct State {
    job: Option<(u64, Work)>,
    motion: Option<Motion>,
    busy: bool,
    running: bool,
    error: Option<String>,
    notice: Option<String>,
}
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    generation: AtomicU64,
    stopped: AtomicBool,
}
fn lock(mutex: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
pub(crate) struct Operations {
    shared: Arc<Shared>,
    worker: Option<std::thread::JoinHandle<()>>,
}
pub(crate) struct Drag {
    shared: Arc<Shared>,
    id: u64,
    last: std::cell::Cell<(i32, i32)>,
}
impl Operations {
    pub fn new() -> Result<Self, String> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            generation: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
        });
        let worker_shared = shared.clone();
        let worker = std::thread::Builder::new()
            .name("winsizep-geometry".into())
            .spawn(move || run(worker_shared))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }
    fn submit(&self, work: Work, motion: Option<((i32, i32), bool)>) -> u64 {
        let mut state = lock(&self.shared.state);
        let id = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        state.job = Some((id, work));
        state.motion = motion.map(|(point, finished)| Motion {
            id,
            point,
            finished,
        });
        state.busy = true;
        state.error = None;
        state.notice = None;
        self.shared.wake.notify_one();
        id
    }
    pub fn apply(&self, hwnd: HWND, request: Request, cfg: Config, path: PathBuf, point: POINT) {
        self.submit(
            Work::Apply {
                hwnd: hwnd as usize,
                request,
                cfg,
                path,
                point: (point.x, point.y),
            },
            None,
        );
    }
    pub fn start_drag(&self, hwnd: HWND, origin: POINT, resize: bool, cfg: Config) -> Drag {
        let id = self.submit(
            Work::Drag {
                hwnd: hwnd as usize,
                origin: (origin.x, origin.y),
                resize,
                cfg,
            },
            Some(((origin.x, origin.y), false)),
        );
        Drag {
            shared: self.shared.clone(),
            id,
            last: std::cell::Cell::new((origin.x, origin.y)),
        }
    }
    pub fn cancel(&self) {
        cancel(&self.shared, None);
    }
    pub fn pending(&self) -> bool {
        lock(&self.shared.state).busy
    }
    pub fn poll(&self) -> Result<(), String> {
        lock(&self.shared.state).error.take().map_or(Ok(()), Err)
    }
    pub fn take_notice(&self) -> Option<String> {
        lock(&self.shared.state).notice.take()
    }
}
impl Drop for Operations {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn cancel(shared: &Shared, id: Option<u64>) {
    let mut state = lock(&shared.state);
    if id.is_none_or(|id| shared.generation.load(Ordering::Acquire) == id) {
        shared.generation.fetch_add(1, Ordering::AcqRel);
        state.job = None;
        state.motion = None;
        if !state.running {
            state.busy = false;
        }
    }
    shared.wake.notify_one();
}
impl Drag {
    pub fn follow(&self, point: POINT) -> Result<(), String> {
        self.last.set((point.x, point.y));
        let mut state = lock(&self.shared.state);
        if let Some(error) = state.error.take() {
            return Err(error);
        }
        if self.shared.generation.load(Ordering::Acquire) == self.id {
            state.motion = Some(Motion {
                id: self.id,
                point: (point.x, point.y),
                finished: false,
            });
            self.shared.wake.notify_one();
        }
        Ok(())
    }
    pub fn cancel(&self) -> Result<(), String> {
        cancel(&self.shared, Some(self.id));
        Ok(())
    }
}
impl Drop for Drag {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        if self.shared.generation.load(Ordering::Acquire) == self.id {
            state.motion = Some(Motion {
                id: self.id,
                point: self.last.get(),
                finished: true,
            });
        }
        self.shared.wake.notify_one();
    }
}
fn run(shared: Arc<Shared>) {
    // SAFETY: only copied window handles enter this thread; native geometry and
    // Drag objects stay here for their entire lifetime.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut drag: Option<(u64, desktop::Drag)> = None;
    loop {
        let (job, motion) = {
            let mut state = lock(&shared.state);
            state.running = false;
            state.busy = drag.is_some() || state.job.is_some() || state.motion.is_some();
            while state.job.is_none()
                && state.motion.is_none()
                && !shared.stopped.load(Ordering::Acquire)
                && drag
                    .as_ref()
                    .is_none_or(|(id, _)| *id == shared.generation.load(Ordering::Acquire))
            {
                state = shared.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            state.running = true;
            (state.job.take(), state.motion.take())
        };
        if drag.as_ref().is_some_and(|(id, _)| {
            *id != shared.generation.load(Ordering::Acquire)
                || shared.stopped.load(Ordering::Acquire)
        }) && let Some((_, old)) = drag.take()
        {
            let _ = old.cancel();
        }
        if shared.stopped.load(Ordering::Acquire) {
            let mut state = lock(&shared.state);
            state.running = false;
            state.busy = false;
            return;
        }
        if let Some((id, job)) = job {
            if shared.generation.load(Ordering::Acquire) != id {
                continue;
            }
            CANCELLATION.with_borrow_mut(|c| *c = Some((shared.clone(), id)));
            let mut notice = None;
            let result = match job {
                Work::Apply {
                    hwnd,
                    request,
                    cfg,
                    path,
                    point,
                } => {
                    let applied = desktop::apply(
                        hwnd as HWND,
                        &request,
                        &cfg,
                        &path,
                        POINT {
                            x: point.0,
                            y: point.1,
                        },
                    );
                    if applied.is_ok() {
                        if request.top.is_some()
                            && let Ok(top) = desktop::topmost(hwnd as HWND)
                        {
                            notice = Some(
                                if top {
                                    cfg.tr("Always on top enabled", "已置顶")
                                } else {
                                    cfg.tr("Always on top disabled", "已取消置顶")
                                }
                                .to_owned(),
                            );
                        } else if let Some(opacity) = request.opacity {
                            notice = Some(if cfg.zh {
                                format!("不透明度：{opacity}%")
                            } else {
                                format!("Opacity: {opacity}%")
                            });
                        }
                    }
                    applied
                }
                Work::Drag {
                    hwnd,
                    origin,
                    resize,
                    cfg,
                } => desktop::Drag::start(
                    hwnd as HWND,
                    POINT {
                        x: origin.0,
                        y: origin.1,
                    },
                    resize,
                    &cfg,
                )
                .map(|d| drag = Some((id, d))),
            };
            CANCELLATION.with_borrow_mut(|c| *c = None);
            let mut state = lock(&shared.state);
            if shared.generation.load(Ordering::Acquire) == id {
                if let Err(error) = result {
                    state.error = Some(error);
                    drag = None;
                    state.motion = None;
                } else if let Some(text) = notice {
                    state.notice = Some(text);
                }
                state.busy = drag.is_some() || state.job.is_some();
            }
        }
        if let Some(motion) = motion
            && let Some((id, active)) = &drag
            && *id == motion.id
            && (motion.finished || shared.generation.load(Ordering::Acquire) == *id)
        {
            let mut result = active.follow(POINT {
                x: motion.point.0,
                y: motion.point.1,
            });
            if motion.finished && result.is_ok() {
                // Once released (motion.finished), the drag is committed: drain pending
                // updates without reverting them if a new action or exit arrives.
                while active.pending() && !shared.stopped.load(Ordering::Acquire) {
                    if let Err(error) = active.status() {
                        result = Err(error);
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                if result.is_ok() {
                    result = active.status();
                }
            } else if !motion.finished && result.is_err() {
                // Restore all remaining participating windows when a mid-drag update fails.
                let _ = active.cancel();
            }
            if motion.finished || result.is_err() {
                drag = None;
                let mut state = lock(&shared.state);
                if shared.generation.load(Ordering::Acquire) == motion.id {
                    state.error = result.err();
                }
                state.busy = state.job.is_some();
            }
        }
    }
}
