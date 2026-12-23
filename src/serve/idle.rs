pub(super) const WRITE_RESET_BYTES_MIN: usize = 4096;

#[derive(Clone, Default)]
pub(super) struct Serving(std::sync::Arc<Counts>);

#[derive(Default)]
struct Counts {
    in_service: std::sync::atomic::AtomicUsize,
    left: std::sync::atomic::AtomicU64,
    waker: std::sync::Mutex<Option<std::task::Waker>>,
}

impl Serving {
    pub(super) fn enter(&self) -> InService {
        self.0.in_service.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        InService(self.clone())
    }

    fn register_waker(&self, waker: &std::task::Waker) {
        let mut slot = self.0.waker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match &mut *slot {
            Some(existing) => existing.clone_from(waker),
            None => *slot = Some(waker.clone()),
        }
    }

    fn wake(&self) {
        let waker = self.0.waker.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl handlers::rest::InService for Serving {
    type Guard = InService;

    fn enter(&self) -> Self::Guard {
        Self::enter(self)
    }
}

pub(super) struct InService(Serving);

impl Drop for InService {
    fn drop(&mut self) {
        let counts = &(self.0).0;
        counts.left.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let in_service = counts.in_service.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        assert!(in_service > 0);
        if in_service == 1 {
            self.0.wake();
        }
    }
}

pub(super) struct IdleTimer {
    serving: Serving,
    left: u64,
    timeout: std::time::Duration,
    written_since_reset: usize,
    deadline: std::pin::Pin<Box<tokio::time::Sleep>>,
}

impl IdleTimer {
    pub(super) fn new(timeout: std::time::Duration) -> Self {
        Self::with_initial(timeout, timeout)
    }

    pub(super) fn with_initial(initial: std::time::Duration, timeout: std::time::Duration) -> Self {
        assert!(!initial.is_zero());
        assert!(!timeout.is_zero());
        Self {
            serving: Serving::default(),
            left: 0,
            timeout,
            written_since_reset: 0,
            deadline: Box::pin(tokio::time::sleep(initial)),
        }
    }

    pub(super) fn serving(&self) -> Serving {
        self.serving.clone()
    }

    pub(super) fn is_in_service(&self) -> bool {
        self.serving.0.in_service.load(std::sync::atomic::Ordering::SeqCst) != 0
    }

    pub(super) fn poll_idle(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if self.serving.0.in_service.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            self.serving.register_waker(context.waker());
            if self.serving.0.in_service.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                return std::task::Poll::Pending;
            }
        }
        let left = self.serving.0.left.load(std::sync::atomic::Ordering::SeqCst);
        if left != self.left {
            self.left = left;
            self.reset();
        }
        self.deadline.as_mut().poll(context)
    }

    pub(super) fn poll_deadline(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        self.deadline.as_mut().poll(context)
    }

    pub(super) fn wrote(&mut self, bytes: usize) {
        self.written_since_reset = self.written_since_reset.saturating_add(bytes);
        if self.written_since_reset >= WRITE_RESET_BYTES_MIN {
            self.reset();
        }
    }

    pub(super) fn reset(&mut self) {
        self.written_since_reset = 0;
        self.deadline.as_mut().reset(tokio::time::Instant::now() + self.timeout);
    }
}
