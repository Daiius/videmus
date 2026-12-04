//! 停止の合図で、処理中のリクエストを返し切ってから終了する（prd/02 §3.2）。
//!
//! Node 版の `media-server/src/lib/gracefulShutdown.ts` と同じ手順:
//! 合図を受けても**受け付けたまま**、処理中（ハンドラと応答の本文の書き出し）が 0 になり、
//! [`SETTLE`] のあいだ新しく始まらないのを待つ（上限 [`TIMEOUT`]）→ 受け付けを止める → 資源を閉じる → 終了。
//! 合図の時点で止めないのは、待つあいだ前段のプロキシが閉じた受け口へ繋ぎに行き、新しいリクエストが 502 になるため。
//! 受け付けを止めた後に既存の接続から届いたリクエストは、ハンドラに渡さず 503（`Retry-After: 1`）で断る。

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::Notify;

/// 処理中のリクエストを待つ上限。資源を閉じる時間を足しても docker の停止の猶予 10 秒に収める
pub const TIMEOUT: Duration = Duration::from_millis(7_500);
/// 処理中が 0 になってから、新しいリクエストが始まらないのを見届ける時間
pub const SETTLE: Duration = Duration::from_millis(150);

/// 処理中の数と、受け付けを止めたか
#[derive(Default)]
pub struct Tracker {
    in_flight: AtomicUsize,
    /// 始まったリクエストの通し番号（待つあいだに新しく始まったかを見る）
    started: AtomicU64,
    stopped: AtomicBool,
    changed: Notify,
}

/// drop されたときに処理中の数を 1 つ戻す
struct InFlight(Arc<Tracker>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
        self.0.changed.notify_waiters();
    }
}

impl Tracker {
    fn begin(self: &Arc<Self>) -> InFlight {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        self.started.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_waiters();
        InFlight(self.clone())
    }

    /// 処理中が 0 のまま [`SETTLE`] 経つまで待つ。上限に達したら `false`
    pub async fn drain(&self, timeout: Duration, settle: Duration) -> bool {
        tokio::time::timeout(timeout, async {
            loop {
                // 通知を先に購読してから数を読む（読んだ後の変化を取りこぼさない）
                let notified = self.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.in_flight.load(Ordering::SeqCst) > 0 {
                    notified.await;
                    continue;
                }
                let before = self.started.load(Ordering::SeqCst);
                tokio::time::sleep(settle).await;
                if self.in_flight.load(Ordering::SeqCst) == 0
                    && self.started.load(Ordering::SeqCst) == before
                {
                    return;
                }
            }
        })
        .await
        .is_ok()
    }

    /// 受け付けを止める（以後のリクエストは 503）
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

/// すべてのリクエストを数える middleware。止めた後は 503 で断る
pub async fn track(State(tracker): State<Arc<Tracker>>, req: Request, next: Next) -> Response {
    if tracker.stopped.load(Ordering::SeqCst) {
        let mut res = (StatusCode::SERVICE_UNAVAILABLE, "shutting down").into_response();
        let headers = res.headers_mut();
        headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
        headers.insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return res;
    }
    let guard = tracker.begin();
    let res = next.run(req).await;
    // 本文を書き終える（または接続が切れて本文が捨てられる）まで数える
    res.map(|body| {
        Body::new(TrackedBody {
            inner: body,
            _guard: guard,
        })
    })
}

struct TrackedBody {
    inner: Body,
    _guard: InFlight,
}

impl HttpBody for TrackedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(30);

    fn app(tracker: Arc<Tracker>) -> axum::Router {
        axum::Router::new()
            .route("/", axum::routing::get(|| async { "ok" }))
            .layer(axum::middleware::from_fn_with_state(tracker, track))
    }

    async fn call(app: axum::Router) -> Response {
        use tower::ServiceExt;
        app.oneshot(Request::new(Body::empty())).await.unwrap()
    }

    #[tokio::test]
    async fn passes_requests_before_stop_and_counts_until_body_is_dropped() {
        let t = Arc::new(Tracker::default());
        let res = call(app(t.clone())).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            t.in_flight.load(Ordering::SeqCst),
            1,
            "本文を書き終えるまで処理中"
        );
        drop(res);
        assert_eq!(t.in_flight.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn rejects_with_503_after_stop() {
        let t = Arc::new(Tracker::default());
        t.stop();
        let res = call(app(t.clone())).await;
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(res.headers()[header::RETRY_AFTER], "1");
        assert_eq!(res.headers()[header::CONNECTION], "close");
        assert_eq!(
            t.in_flight.load(Ordering::SeqCst),
            0,
            "断ったリクエストは数えない"
        );
    }

    #[tokio::test]
    async fn drains_immediately_when_idle() {
        let t = Arc::new(Tracker::default());
        assert!(t.drain(Duration::from_secs(1), SHORT).await);
    }

    #[tokio::test]
    async fn waits_for_in_flight_request() {
        let t = Arc::new(Tracker::default());
        let guard = t.begin();
        let t2 = t.clone();
        let drain = tokio::spawn(async move { t2.drain(Duration::from_secs(1), SHORT).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!drain.is_finished(), "処理中があるうちは終わらない");
        drop(guard);
        assert!(drain.await.unwrap());
    }

    #[tokio::test]
    async fn gives_up_at_timeout() {
        let t = Arc::new(Tracker::default());
        let _guard = t.begin();
        assert!(!t.drain(Duration::from_millis(100), SHORT).await);
    }

    #[tokio::test]
    async fn request_started_during_settle_is_waited_for() {
        let t = Arc::new(Tracker::default());
        let t2 = t.clone();
        let drain = tokio::spawn(async move { t2.drain(Duration::from_secs(2), SHORT * 3).await });
        // 落ち着くのを見届けているあいだに、短いリクエストが始まって終わる
        tokio::time::sleep(SHORT).await;
        drop(t.begin());
        let held = t.begin();
        tokio::time::sleep(SHORT * 4).await;
        assert!(!drain.is_finished(), "途中で始まったリクエストを待つ");
        drop(held);
        assert!(drain.await.unwrap());
    }
}
