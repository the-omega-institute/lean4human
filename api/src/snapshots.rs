use super::*;
use kameo::{
    actor::WeakActorRef,
    error::{ActorStopReason, Infallible},
    message::{Context, Message},
    Actor,
};
use mongodb::bson::DateTime;
use std::future::Future;
use tokio::task::JoinHandle;

pub(super) const WINDOW_MS: i64 = 600_000;

pub(super) trait SnapshotSource: Send + Sync + 'static {
    type Snapshot: Send + 'static;
    const UNAVAILABLE: ApiError;
    const TIMING_OPERATION: &'static str;

    fn load(&self, at: DateTime) -> impl Future<Output = Result<Self::Snapshot>> + Send;
}

pub(super) struct PeriodicSnapshot<S: SnapshotSource> {
    pub(super) source: S,
    snapshots: Snapshots<S::Snapshot>,
    wakeup: Option<JoinHandle<()>>,
}

struct Snapshots<T> {
    latest: Option<T>,
    attempted_window: Option<i64>,
}

impl<T> Default for Snapshots<T> {
    fn default() -> Self {
        Self {
            latest: None,
            attempted_window: None,
        }
    }
}

impl<T> Snapshots<T> {
    async fn update(&mut self, at: DateTime, load: impl Future<Output = Result<T>>) -> Result<()> {
        let window = at.timestamp_millis().div_euclid(WINDOW_MS);
        if self.attempted_window.is_some_and(|last| last >= window) {
            return Ok(());
        }
        self.attempted_window = Some(window);
        self.latest = Some(load.await?);
        Ok(())
    }

    fn until_next(&self, now: DateTime) -> Duration {
        let millis = now.timestamp_millis();
        if self
            .attempted_window
            .is_none_or(|last| last < millis.div_euclid(WINDOW_MS))
        {
            return Duration::ZERO;
        }
        Duration::from_millis((WINDOW_MS - millis.rem_euclid(WINDOW_MS)) as u64)
    }
}

struct Refresh;
pub(super) struct GetSnapshot;

impl<S: SnapshotSource> Actor for PeriodicSnapshot<S> {
    type Args = S;
    type Error = Infallible;

    async fn on_start(source: S, actor: ActorRef<Self>) -> std::result::Result<Self, Infallible> {
        let mut board = Self {
            source,
            snapshots: Snapshots::default(),
            wakeup: None,
        };
        board.refresh_and_schedule(&actor).await;
        Ok(board)
    }

    async fn on_stop(
        &mut self,
        _: WeakActorRef<Self>,
        _: ActorStopReason,
    ) -> std::result::Result<(), Infallible> {
        if let Some(wakeup) = self.wakeup.take() {
            wakeup.abort();
            let _ = wakeup.await;
        }
        Ok(())
    }
}

impl<S: SnapshotSource> PeriodicSnapshot<S> {
    pub(super) fn replace(&mut self, snapshot: S::Snapshot) {
        self.snapshots.latest = Some(snapshot);
    }

    pub(super) fn latest(&self) -> Option<&S::Snapshot> {
        self.snapshots.latest.as_ref()
    }

    pub(super) fn latest_mut(&mut self) -> Option<&mut S::Snapshot> {
        self.snapshots.latest.as_mut()
    }

    async fn refresh(&mut self, at: DateTime) -> Result<()> {
        let load = crate::logging::timed_result(S::TIMING_OPERATION, self.source.load(at));
        self.snapshots.update(at, load).await
    }

    async fn refresh_and_schedule(&mut self, actor: &ActorRef<Self>) {
        if let Err(error) = self.refresh(DateTime::now()).await {
            tracing::warn!(
                event = "snapshot_refresh_failed",
                source = std::any::type_name::<S>(),
                code = error.1
            );
        }
        let delay = self.snapshots.until_next(DateTime::now());
        let actor = actor.downgrade();
        // A sleeping sender must release the actor when its last external owner disappears.
        self.wakeup = Some(tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            if let Some(actor) = actor.upgrade() {
                let _ = actor.tell(Refresh).await;
            }
        }));
    }
}

impl<S: SnapshotSource> Message<Refresh> for PeriodicSnapshot<S> {
    type Reply = ();

    async fn handle(&mut self, _: Refresh, context: &mut Context<Self, ()>) {
        self.refresh_and_schedule(context.actor_ref()).await;
    }
}

impl<S: SnapshotSource> Message<GetSnapshot> for PeriodicSnapshot<S>
where
    S::Snapshot: Clone,
{
    type Reply = Result<S::Snapshot>;

    async fn handle(&mut self, _: GetSnapshot, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        self.latest().cloned().ok_or(S::UNAVAILABLE)
    }
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct RefreshAt(pub(crate) DateTime);

#[cfg(test)]
impl<S: SnapshotSource> Message<RefreshAt> for PeriodicSnapshot<S> {
    type Reply = Result<()>;

    async fn handle(&mut self, at: RefreshAt, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        self.refresh(at.0).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAD_DATA: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "test_unavailable");

    fn at(hour: i64, minute: i64, second: i64) -> DateTime {
        DateTime::from_millis(((hour * 60 + minute) * 60 + second) * 1_000)
    }

    #[tokio::test]
    async fn refreshes_on_the_clock_and_keeps_the_last_success_after_a_failed_window() {
        let mut snapshots = Snapshots::default();
        assert_eq!(snapshots.until_next(at(12, 7, 0)), Duration::ZERO);
        snapshots
            .update(at(12, 7, 0), async { Ok(at(12, 7, 0)) })
            .await
            .unwrap();
        assert_eq!(snapshots.until_next(at(12, 7, 0)), Duration::from_secs(180));
        snapshots
            .update(at(12, 9, 59), async { panic!("early refresh") })
            .await
            .unwrap();
        assert_eq!(snapshots.until_next(at(12, 10, 3)), Duration::ZERO);
        assert!(snapshots
            .update(at(12, 10, 3), async { Err(BAD_DATA) })
            .await
            .is_err());
        snapshots
            .update(at(12, 11, 0), async { panic!("retried a failed window") })
            .await
            .unwrap();
        assert_eq!(snapshots.latest, Some(at(12, 7, 0)));
        assert_eq!(
            snapshots.until_next(at(12, 10, 3)),
            Duration::from_secs(597)
        );
        snapshots
            .update(at(12, 50, 0), async { Ok(at(12, 50, 0)) })
            .await
            .unwrap();
        assert_eq!(snapshots.until_next(at(12, 59, 59)), Duration::from_secs(1));
        assert_eq!(snapshots.until_next(at(13, 0, 0)), Duration::ZERO);
    }

    struct TestSource {
        fail_at: Option<DateTime>,
    }

    impl SnapshotSource for TestSource {
        type Snapshot = DateTime;
        const UNAVAILABLE: ApiError = BAD_DATA;
        const TIMING_OPERATION: &'static str = "snapshot_test";

        async fn load(&self, at: DateTime) -> Result<DateTime> {
            if Some(at) == self.fail_at {
                return Err(BAD_DATA);
            }
            Ok(at)
        }
    }

    #[tokio::test]
    async fn only_actual_snapshot_loads_produce_timing_samples() {
        let failed_window = at(12, 10, 0);
        let mut board = PeriodicSnapshot {
            source: TestSource {
                fail_at: Some(failed_window),
            },
            snapshots: Snapshots::default(),
            wakeup: None,
        };
        let ((), records) = crate::logging::tests::capture(async {
            board.refresh(at(12, 0, 0)).await.unwrap();
            board.refresh(at(12, 9, 0)).await.unwrap();
            assert!(board.refresh(failed_window).await.is_err());
            board.refresh(at(12, 11, 0)).await.unwrap();
        })
        .await;
        assert_eq!(board.latest(), Some(&at(12, 0, 0)));
        let outcomes: Vec<_> = records
            .iter()
            .map(|record| &record["fields"])
            .filter(|fields| fields["event"] == "operation_timing")
            .map(|fields| {
                assert_eq!(fields["operation"], "snapshot_test");
                assert!(fields["duration_ms"].as_f64().unwrap() >= 0.0);
                fields["outcome"].as_str().unwrap()
            })
            .collect();
        assert_eq!(outcomes, ["ok", "error"]);
    }

    #[tokio::test]
    async fn startup_publishes_and_the_wakeup_does_not_keep_the_actor_alive() {
        let actor = PeriodicSnapshot::spawn(TestSource { fail_at: None });
        let first = actor.ask(GetSnapshot).await.unwrap();
        let next = DateTime::from_millis(first.timestamp_millis() + WINDOW_MS);
        actor.ask(RefreshAt(next)).await.unwrap();
        assert_eq!(actor.ask(GetSnapshot).await.unwrap(), next);

        let lifetime = actor.downgrade();
        drop(actor);
        tokio::time::timeout(Duration::from_secs(1), lifetime.wait_for_shutdown())
            .await
            .expect("wakeup task held the actor alive");
    }
}
