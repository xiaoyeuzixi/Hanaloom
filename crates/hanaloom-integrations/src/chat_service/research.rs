use hanaloom_core::{AppError, SearchProvider};
use std::time::Duration;
use tokio::{
    sync::{Mutex as AsyncMutex, Semaphore},
    time::Instant,
};

pub(super) struct SearchQueue {
    slots: Semaphore,
    next_public: AsyncMutex<Option<Instant>>,
}
impl Default for SearchQueue {
    fn default() -> Self {
        Self {
            slots: Semaphore::new(4),
            next_public: AsyncMutex::default(),
        }
    }
}

impl SearchQueue {
    pub(super) async fn acquire(
        &self,
        provider: SearchProvider,
    ) -> Result<tokio::sync::SemaphorePermit<'_>, AppError> {
        let permit = self
            .slots
            .acquire()
            .await
            .map_err(|_| AppError::new("search_queue", "搜索队列已关闭。"))?;
        if provider == SearchProvider::Mwmbl {
            let mut next = self.next_public.lock().await;
            if let Some(time) = *next {
                tokio::time::sleep_until(time).await;
            }
            *next = Some(Instant::now() + Duration::from_secs(1));
        }
        Ok(permit)
    }
}
