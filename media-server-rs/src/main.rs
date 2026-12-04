//! videmus の media-server（Rust 版・試作）。Node 版（`media-server/`）と同じ HTTP の API を持つ。
//!
//! mediasoup の worker は、Node 版のような子プロセスではなく、このプロセスの中のスレッドとして動く。

mod media;
mod routes;
mod version;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mediasoup::prelude::*;
use tracing_subscriber::EnvFilter;

use crate::media::MediaConfig;
use crate::routes::AppState;

/// 停止の合図から、処理中のリクエストを待つ上限（Node 版と同じ。docker の停止の猶予 10 秒に収める）
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(7_500);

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
        runtime: tokio::runtime::Handle::current(),
    });

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!("Media Server is running on http://localhost:{port}");

    // 停止の合図で受け付けを止め、処理中のリクエストを待ってから（上限つき）mediasoup を閉じて終わる。
    // **進行中の配信・視聴は切れる**（配信のリソースはメモリにだけある。prd/04 §2）。
    // Node 版は待つあいだも受け付けを続けるが、こちらは合図の時点で受け付けを止める（axum の既定の振る舞い）
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let mut server = tokio::spawn(
        axum::serve(listener, routes::router(state.clone()))
            .with_graceful_shutdown(async {
                stop_rx.await.ok();
            })
            .into_future(),
    );

    tokio::select! {
        reason = shutdown_signal() => {
            tracing::info!("[shutdown] {reason} を受けた。処理中のリクエストを待つ（上限 {SHUTDOWN_TIMEOUT:?}）");
            let _ = stop_tx.send(());
            match tokio::time::timeout(SHUTDOWN_TIMEOUT, &mut server).await {
                Ok(_) => tracing::info!("[shutdown] 処理中のリクエストが終わった"),
                Err(_) => tracing::warn!("[shutdown] {SHUTDOWN_TIMEOUT:?} を過ぎたので待つのをやめた"),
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
