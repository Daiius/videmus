//! HTTP のルート。パス・ステータス・本文の形は Node 版（`media-server/src/app.ts`）に合わせる。
//! resource-server は変えずに、向け先を差し替えるだけで使えるようにするため。

use std::sync::{Arc, Weak};

use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router as HttpRouter};
use mediasoup::prelude::*;
use mediasoup::types::data_structures::IceState;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::media::{self, Resources, ResourcesDict, StreamerResources};
use crate::version::BuildVersion;
use crate::whip;

pub struct AppState {
    pub resources: ResourcesDict,
    /// Router を作る worker
    pub worker: Worker,
    pub webrtc_server: WebRtcServer,
    pub version: BuildVersion,
    /// resource-server の公開 URL（WHIP の応答の Location に使う。環境変数 API_URL）
    pub api_url: String,
    /// mediasoup のイベント（worker のスレッドで呼ばれる）から、後始末を tokio に渡すため
    pub runtime: tokio::runtime::Handle,
}

/// Node 版の `VidemusError`。本文は text/plain のメッセージ
pub enum VidemusError {
    ResourceNotFound(String),
    #[allow(dead_code)] // Node 版にもあるが、今はどのルートも返さない
    NotAvailable(String),
    Unexpected(String),
}

impl IntoResponse for VidemusError {
    fn into_response(self) -> Response {
        match self {
            Self::ResourceNotFound(m) => (StatusCode::NOT_FOUND, m).into_response(),
            Self::NotAvailable(m) => (StatusCode::FORBIDDEN, m).into_response(),
            Self::Unexpected(m) => {
                tracing::error!("{m}");
                (StatusCode::INTERNAL_SERVER_ERROR, m).into_response()
            }
        }
    }
}

type Result<T> = std::result::Result<T, VidemusError>;

fn stream_not_found(stream_id: &str) -> VidemusError {
    VidemusError::ResourceNotFound(format!("resoures with stream id {stream_id} doesn't exist"))
}

fn transport_not_found(transport_id: &str, stream_id: &str) -> VidemusError {
    VidemusError::ResourceNotFound(format!(
        "transportId {transport_id} is not found in resources with streamId {stream_id}"
    ))
}

pub fn router(state: Arc<AppState>) -> HttpRouter {
    HttpRouter::new()
        .route("/whip/{id}", post(post_whip))
        .route("/whip/test-broadcast/{id}", delete(delete_whip))
        .route("/streaming-status/{channel_id}", get(get_streaming_status))
        .route(
            "/mediasoup/router-rtp-capabilities/{id}",
            get(get_router_rtp_capabilities),
        )
        .route(
            "/mediasoup/streamer-transport-parameters/{id}",
            get(get_streamer_transport_parameters),
        )
        .route(
            "/mediasoup/client-connect/{stream_id}/{transport_id}",
            post(post_client_connect),
        )
        .route(
            "/mediasoup/consumer-parameters/{stream_id}/{transport_id}",
            post(post_consumer_parameters),
        )
        .route(
            "/mediasoup/resume-consumer/{stream_id}/{transport_id}",
            post(post_resume_consumer),
        )
        .route(
            "/internal/viewer-count/{broadcast_id}",
            get(get_viewer_count),
        )
        .route(
            "/internal/update-stream-id/{broadcast_id}",
            post(post_update_stream_id),
        )
        .route("/version", get(get_version))
        .layer(axum::middleware::from_fn(log_request))
        .with_state(state)
}

/// リクエストと応答のステータスのログ（Node 版の `[MEDIA←]` / `[MEDIA→]`）
async fn log_request(req: Request, next: Next) -> Response {
    {
        let h = |name: header::HeaderName| {
            req.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned()
        };
        tracing::info!(
            "[MEDIA←] {} {} host={} content-type={} content-length={}",
            req.method(),
            req.uri(),
            h(header::HOST),
            h(header::CONTENT_TYPE),
            h(header::CONTENT_LENGTH),
        );
    }
    let res = next.run(req).await;
    tracing::info!("[MEDIA→] {}", res.status().as_u16());
    res
}

/// WHIP の受信（OBS の配信開始）。offer を読み、配信のリソース（Router・Transport・Producer）を作って answer を返す。
///
/// Node 版との違い: Node 版は最初に配信のエントリを登録し、途中で失敗してもエントリを残す
/// （視聴の側から「配信中」に見える）。こちらは全部できてから登録し、失敗したら何も残さない
async fn post_whip(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(channel_id) = headers
        .get("X-Current-Channel-Id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    else {
        return (
            StatusCode::BAD_REQUEST,
            "X-Current-Channel-Id header is required",
        )
            .into_response();
    };
    let offer = String::from_utf8_lossy(&body);

    match create_broadcast(&state, &offer).await {
        Ok((resources, answer)) => {
            // 同じ配信 ID の古いエントリがあれば置き換える（古い Router と配下はここで閉じる）
            let mut resources = resources;
            resources.stream_id = channel_id;
            let old = state
                .resources
                .lock()
                .unwrap()
                .insert(id.clone(), resources);
            drop(old);

            let location = format!("{}/whip/test-broadcast/{id}", state.api_url);
            let mut res = (StatusCode::CREATED, answer).into_response();
            let h = res.headers_mut();
            // Node 版（Hono の c.text）と同じ Content-Type
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=UTF-8"),
            );
            if let Ok(v) = HeaderValue::from_str(&location) {
                h.insert(header::LOCATION, v);
            }
            res
        }
        Err(e) => VidemusError::Unexpected(format!("Error during WebRTC offer handling: {e}"))
            .into_response(),
    }
}

/// 配信のリソースを作り、answer の SDP を返す（Node 版の postWhip の本体）
async fn create_broadcast(
    state: &AppState,
    offer: &str,
) -> std::result::Result<(Resources, String), Box<dyn std::error::Error>> {
    let router = state
        .worker
        .create_router(RouterOptions::new(media::media_codecs()))
        .await?;
    let plan = whip::Plan::new(offer, &router.rtp_capabilities())?;

    let transport = media::create_webrtc_transport(&router, &state.webrtc_server).await?;
    transport
        .on_ice_state_change(|ice_state| {
            tracing::debug!(?ice_state, "broadcaster ICE state changed");
        })
        .detach();
    let answer = plan.answer(&whip::TransportInfo {
        ice_parameters: transport.ice_parameters(),
        ice_candidates: transport.ice_candidates(),
        dtls_parameters: &transport.dtls_parameters(),
    })?;

    transport
        .connect(WebRtcTransportRemoteParameters {
            dtls_parameters: plan.dtls_parameters.clone(),
        })
        .await?;

    let mut producers = Vec::new();
    for (kind, rtp_parameters) in plan.producer_parameters()? {
        let producer = transport
            .produce(ProducerOptions::new(kind, rtp_parameters))
            .await?;
        tracing::debug!(producer_id = %producer.id(), ?kind, "producer created");
        producers.push(producer);
    }

    Ok((
        Resources {
            router,
            broadcaster: media::BroadcasterResources {
                transport: Some(transport),
                producers,
            },
            stream_id: String::new(),
            streamers: vec![],
        },
        answer,
    ))
}

/// 配信の停止（OBS の停止ボタン）。配信のエントリを取り除き、配下を全部閉じる
async fn delete_whip(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Result<String> {
    let removed = {
        let mut dict = state.resources.lock().unwrap();
        match dict.get(&id) {
            Some(r) if r.broadcaster.transport.is_some() => dict.remove(&id),
            _ => None,
        }
    };
    let Some(resources) = removed else {
        return Err(VidemusError::ResourceNotFound(format!(
            "resoures with id {id} doesn't exist"
        )));
    };

    if let Some(transport) = &resources.broadcaster.transport {
        match transport.get_stats().await {
            Ok(stats) => tracing::debug!(?stats, "broadcaster transport stats"),
            Err(e) => tracing::warn!("failed to get broadcaster transport stats: {e}"),
        }
        tracing::debug!(transport_id = %transport.id(), "broadcaster transport closed");
    }
    // ここで drop され、Router と配下の transport・producer・consumer が閉じる
    drop(resources);
    Ok(format!("router {id} closed."))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamingStatus {
    streaming_count: usize,
    is_broadcasting: bool,
}

async fn get_streaming_status(
    State(state): State<Arc<AppState>>,
    Path(channel_id): Path<String>,
) -> Result<Json<StreamingStatus>> {
    let mut dict = state.resources.lock().unwrap();
    let (_, resources) = media::find_by_stream_id(&mut dict, &channel_id)
        .ok_or_else(|| stream_not_found(&channel_id))?;
    Ok(Json(StreamingStatus {
        streaming_count: resources.streamers.len(),
        is_broadcasting: true,
    }))
}

async fn get_router_rtp_capabilities(
    State(state): State<Arc<AppState>>,
    Path(stream_id): Path<String>,
) -> Result<Json<RtpCapabilitiesFinalized>> {
    let mut dict = state.resources.lock().unwrap();
    let (_, resources) = media::find_by_stream_id(&mut dict, &stream_id)
        .ok_or_else(|| stream_not_found(&stream_id))?;
    Ok(Json(resources.router.rtp_capabilities().clone()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TransportParameters {
    id: TransportId,
    dtls_parameters: DtlsParameters,
    ice_parameters: IceParameters,
    ice_candidates: Vec<IceCandidate>,
}

/// 視聴者用の transport を作り、ブラウザの mediasoup-client が transport を作るための値を返す
async fn get_streamer_transport_parameters(
    State(state): State<Arc<AppState>>,
    Path(stream_id): Path<String>,
) -> Result<Json<TransportParameters>> {
    let (broadcast_id, router) = {
        let mut dict = state.resources.lock().unwrap();
        let (key, resources) = media::find_by_stream_id(&mut dict, &stream_id)
            .ok_or_else(|| stream_not_found(&stream_id))?;
        (key.clone(), resources.router.clone())
    };

    // TODO: 視聴者の人数の上限はここで見る
    let transport = media::create_webrtc_transport(&router, &state.webrtc_server)
        .await
        .map_err(|e| {
            VidemusError::Unexpected(format!("Error at GET streamer-transport-parameters: {e}"))
        })?;

    release_on_disconnect(&state, &broadcast_id, &transport);

    let params = TransportParameters {
        id: transport.id(),
        dtls_parameters: transport.dtls_parameters(),
        ice_parameters: transport.ice_parameters().clone(),
        ice_candidates: transport.ice_candidates().clone(),
    };

    let mut dict = state.resources.lock().unwrap();
    let Some(resources) = dict.get_mut(&broadcast_id) else {
        // transport を作っているあいだに配信が止まった。transport はここで drop されて閉じる
        return Err(stream_not_found(&stream_id));
    };
    resources.streamers.push(StreamerResources {
        transport,
        consumers: vec![],
    });
    Ok(Json(params))
}

/// 視聴者の transport の ICE が disconnected になったら、その視聴者のリソースを解放する（Node 版と同じ）
fn release_on_disconnect(state: &Arc<AppState>, broadcast_id: &str, transport: &WebRtcTransport) {
    // transport が持つハンドラから state を強く参照すると循環するので Weak にする
    let weak: Weak<AppState> = Arc::downgrade(state);
    let runtime = state.runtime.clone();
    let broadcast_id = broadcast_id.to_owned();
    let transport_id = transport.id();
    transport
        .on_ice_state_change(move |ice_state| {
            tracing::debug!(%transport_id, ?ice_state, "streamer transport ICE state changed");
            if ice_state != IceState::Disconnected {
                return;
            }
            // worker のスレッドで呼ばれるので、取り除く（= 閉じる）処理は tokio 側で行う
            let weak = weak.clone();
            let broadcast_id = broadcast_id.clone();
            runtime.spawn(async move {
                let Some(state) = weak.upgrade() else { return };
                let removed = {
                    let mut dict = state.resources.lock().unwrap();
                    dict.get_mut(&broadcast_id).and_then(|r| {
                        let pos = r
                            .streamers
                            .iter()
                            .position(|s| s.transport.id() == transport_id)?;
                        Some(r.streamers.remove(pos))
                    })
                };
                if removed.is_some() {
                    tracing::debug!(%transport_id, "streamer resources released");
                }
            });
        })
        .detach();
}

/// 視聴者の transport を作った後、ブラウザ側の接続の準備ができたところで呼ばれる
async fn post_client_connect(
    State(state): State<Arc<AppState>>,
    Path((stream_id, transport_id)): Path<(String, String)>,
    body: Bytes,
) -> Result<&'static str> {
    let unexpected = |e: &dyn std::fmt::Display| {
        VidemusError::Unexpected(format!("Error at POST client-connect: {e}"))
    };
    let transport = find_streamer(&state, &stream_id, &transport_id, |s| s.transport.clone())?;
    let dtls_parameters: DtlsParameters =
        serde_json::from_slice(&body).map_err(|e| unexpected(&e))?;

    tracing::info!(
        ice = ?transport.ice_state(),
        dtls = ?transport.dtls_state(),
        "transport state before connect"
    );
    transport
        .connect(WebRtcTransportRemoteParameters { dtls_parameters })
        .await
        .map_err(|e| unexpected(&e))?;
    tracing::info!(
        ice = ?transport.ice_state(),
        dtls = ?transport.dtls_state(),
        "transport state after connect"
    );
    Ok("client connect callback handled")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConsumerParameters {
    id: ConsumerId,
    producer_id: ProducerId,
    kind: MediaKind,
    rtp_parameters: RtpParameters,
}

/// 視聴者の RTP の能力を受け取り、受けられる producer ごとに consumer を（一時停止の状態で）作る
async fn post_consumer_parameters(
    State(state): State<Arc<AppState>>,
    Path((stream_id, transport_id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<Vec<ConsumerParameters>>> {
    let unexpected = |e: &dyn std::fmt::Display| {
        VidemusError::Unexpected(format!("Error at POST consumer-parameters: {e}"))
    };
    let (transport, router, producers) = {
        let mut dict = state.resources.lock().unwrap();
        let (_, resources) = media::find_by_stream_id(&mut dict, &stream_id)
            .ok_or_else(|| stream_not_found(&stream_id))?;
        let transport = find_in(resources, &transport_id)
            .map(|s| s.transport.clone())
            .ok_or_else(|| transport_not_found(&transport_id, &stream_id))?;
        (
            transport,
            resources.router.clone(),
            resources.broadcaster.producers.clone(),
        )
    };
    let capabilities: RtpCapabilities =
        serde_json::from_slice(&body).map_err(|e| unexpected(&e))?;

    let mut consumers = Vec::new();
    for producer in &producers {
        if !router.can_consume(&producer.id(), &capabilities) {
            tracing::warn!(%stream_id, producer_id = %producer.id(), "cannot consume producer");
            continue;
        }
        let mut options = ConsumerOptions::new(producer.id(), capabilities.clone());
        options.paused = true;
        let consumer = transport
            .consume(options)
            .await
            .map_err(|e| unexpected(&e))?;
        tracing::debug!(consumer_id = %consumer.id(), kind = ?consumer.kind(), "consumer created");
        consumers.push(consumer);
    }

    let params = consumers
        .iter()
        .map(|c| ConsumerParameters {
            id: c.id(),
            producer_id: c.producer_id(),
            kind: c.kind(),
            rtp_parameters: c.rtp_parameters().clone(),
        })
        .collect();

    // 視聴者のエントリに consumer を持たせる。途中で視聴者や配信が消えていれば、ここで drop されて閉じる
    let mut dict = state.resources.lock().unwrap();
    if let Some((_, resources)) = media::find_by_stream_id(&mut dict, &stream_id)
        && let Some(streamer) = resources
            .streamers
            .iter_mut()
            .find(|s| s.transport.id().to_string() == transport_id)
    {
        streamer.consumers.extend(consumers);
    }
    Ok(Json(params))
}

/// ブラウザ側の再生の準備ができたところで、一時停止で作った consumer を再開する
async fn post_resume_consumer(
    State(state): State<Arc<AppState>>,
    Path((stream_id, transport_id)): Path<(String, String)>,
) -> Result<&'static str> {
    let consumers = find_streamer(&state, &stream_id, &transport_id, |s| s.consumers.clone())?;
    for consumer in &consumers {
        consumer
            .resume()
            .await
            .map_err(|e| VidemusError::Unexpected(format!("Error at POST resume-consumer: {e}")))?;
    }
    Ok("")
}

fn find_in<'a>(resources: &'a Resources, transport_id: &str) -> Option<&'a StreamerResources> {
    resources
        .streamers
        .iter()
        .find(|s| s.transport.id().to_string() == transport_id)
}

/// 視聴用 ID と transport ID から視聴者のエントリを探し、要るものを取り出す（ロックはすぐ外す）
fn find_streamer<T>(
    state: &AppState,
    stream_id: &str,
    transport_id: &str,
    pick: impl FnOnce(&StreamerResources) -> T,
) -> Result<T> {
    let mut dict = state.resources.lock().unwrap();
    let (_, resources) = media::find_by_stream_id(&mut dict, stream_id)
        .ok_or_else(|| stream_not_found(stream_id))?;
    find_in(resources, transport_id)
        .map(pick)
        .ok_or_else(|| transport_not_found(transport_id, stream_id))
}

/// 内部 API（resource-server から）: 視聴者数と、配信のリソースがあるか
async fn get_viewer_count(
    State(state): State<Arc<AppState>>,
    Path(broadcast_id): Path<String>,
) -> Json<serde_json::Value> {
    let dict = state.resources.lock().unwrap();
    let resources = dict.get(&broadcast_id);
    Json(json!({
        "count": resources.map_or(0, |r| r.streamers.len()),
        "exists": resources.is_some(),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateStreamId {
    new_stream_id: String,
}

/// 内部 API（resource-server から）: 視聴用 ID を差し替える
async fn post_update_stream_id(
    State(state): State<Arc<AppState>>,
    Path(broadcast_id): Path<String>,
    body: Bytes,
) -> Response {
    let Ok(UpdateStreamId { new_stream_id }) = serde_json::from_slice(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "success": false, "error": "newStreamId (string) is required" })),
        )
            .into_response();
    };
    let mut dict = state.resources.lock().unwrap();
    match dict.get_mut(&broadcast_id) {
        Some(resources) => {
            resources.stream_id = new_stream_id;
            Json(json!({ "updated": true })).into_response()
        }
        None => (StatusCode::NOT_FOUND, Json(json!({ "updated": false }))).into_response(),
    }
}

/// ビルドの版（prd/05 §4）
async fn get_version(State(state): State<Arc<AppState>>) -> Json<BuildVersion> {
    Json(state.version.clone())
}
