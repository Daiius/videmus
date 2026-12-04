//! videmus の media-server（Rust 版・試作）。Node 版（`media-server/`）と同じ HTTP の API を持つ。
//!
//! mediasoup の worker は、Node 版のような子プロセスではなく、このプロセスの中のスレッドとして動く。

mod media;
mod routes;
mod shutdown;
mod version;
mod whip;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mediasoup::prelude::*;
use tracing_subscriber::EnvFilter;

use crate::media::MediaConfig;
use crate::routes::AppState;

/// 受け付けを止めた後、サーバ（残った接続）が閉じるのを待つ上限。
/// 処理中を待つ上限 7.5 秒と足して、docker の停止の猶予 10 秒に収める
const CLOSE_TIMEOUT: Duration = Duration::from_millis(500);

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        // docker のログに色の制御文字を混ぜない（端末に出すときだけ色を付ける）
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4001);

    // WorkerManager は worker を動かすスレッドを持つ。終了まで生かしておく
    let manager = WorkerManager::new();
    let (worker, webrtc_server) =
        media::create_worker_and_server(&manager, &MediaConfig::from_env()).await?;

    let state = Arc::new(AppState {
        resources: Mutex::default(),
        worker,
        webrtc_server,
        version: version::build_version_from_env(),
        api_url: std::env::var("API_URL").unwrap_or_default(),
        runtime: tokio::runtime::Handle::current(),
    });

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!("Media Server is running on http://localhost:{port}");

    // 停止の合図を受けても受け付けたまま、処理中のリクエストを返し切ってから止める（prd/02 §3.2。shutdown.rs）。
    // **進行中の配信・視聴は切れる**（配信のリソースはメモリにだけある。prd/04 §2）
    let tracker = Arc::new(shutdown::Tracker::default());
    let app = routes::router(state.clone()).layer(axum::middleware::from_fn_with_state(
        tracker.clone(),
        shutdown::track,
    ));
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let mut server = tokio::spawn(
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                stop_rx.await.ok();
            })
            .into_future(),
    );

    tokio::select! {
        reason = shutdown_signal() => {
            // 2 回目以降の合図は、購読したまま何もしない（無視する）
            tracing::info!(
                "[shutdown] {reason} を受けた。受け付けたまま、処理中のリクエストを待つ（上限 {:?}）",
                shutdown::TIMEOUT,
            );
            if tracker.drain(shutdown::TIMEOUT, shutdown::SETTLE).await {
                tracing::info!("[shutdown] 処理中のリクエストが終わった");
            } else {
                tracing::warn!("[shutdown] {:?} を過ぎたので待つのをやめた", shutdown::TIMEOUT);
            }
            tracker.stop();
            let _ = stop_tx.send(());
            tracing::info!("[shutdown] 受け付けを止めた");
            if tokio::time::timeout(CLOSE_TIMEOUT, &mut server).await.is_err() {
                tracing::warn!("[shutdown] {CLOSE_TIMEOUT:?} のうちに接続が閉じ切らなかった");
            }
        }
        result = &mut server => {
            result??;
            return Ok(());
        }
    }

    // 配信のリソースを drop して閉じる（worker・WebRtcServer は state と一緒に、プロセスの終了で片付く）
    state.resources.lock().unwrap().clear();
    tracing::info!("[shutdown] 終了する");
    Ok(())
}

async fn shutdown_signal() -> &'static str {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM の購読に失敗");
    let mut int = signal(SignalKind::interrupt()).expect("SIGINT の購読に失敗");
    tokio::select! {
        _ = term.recv() => "SIGTERM",
        _ = int.recv() => "SIGINT",
    }
}
