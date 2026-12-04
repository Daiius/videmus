//! mediasoup の worker・WebRtcServer と、配信ごとのリソースの持ち方。
//!
//! Node 版の `media-server/src/resources.ts` と `codecs.ts` に当たる。
//!
//! Node 版との違い: Rust の mediasoup のオブジェクト（Router・Transport・Producer・Consumer）は、
//! 最後の参照が drop されたときに閉じる。そのため、配信のエントリを `resources` から取り除くと、
//! その配下は全部閉じる（Node 版の DELETE /whip は Router を閉じずに残していた）。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::num::{NonZeroU8, NonZeroU32};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use mediasoup::prelude::*;
use mediasoup::worker::{WorkerDtlsFiles, WorkerLogLevel, WorkerLogTag};

/// 配信者用のリソース
pub struct BroadcasterResources {
    /// 配信者から router に向けた transport。post_whip は作り終えてから登録するので、辞書の中では常に `Some`
    /// （Node 版は途中で失敗すると undefined のまま残していた。DELETE /whip の 404 の条件を Node 版とそろえるため `Option` のままにする）
    pub transport: Option<WebRtcTransport>,
    /// 配信者の transport の producer（今は音声と映像の 1 つずつ）
    pub producers: Vec<Producer>,
}

/// 視聴者 1 人ぶんのリソース
pub struct StreamerResources {
    pub transport: WebRtcTransport,
    pub consumers: Vec<Consumer>,
}

/// 配信 ID をキーに持つ、配信者と視聴者のリソースの組
pub struct Resources {
    pub router: Router,
    pub broadcaster: BroadcasterResources,
    /// 視聴用の ID（現在のチャンネル ID）。配信中にも変わりうる
    pub stream_id: String,
    pub streamers: Vec<StreamerResources>,
}

/// 配信 ID → リソース。ロックを持ったまま `.await` しない（mediasoup の呼び出しの前に、要るものを clone して外す）
pub type ResourcesDict = Mutex<HashMap<String, Resources>>;

/// 配信の辞書のロックを取る。ほかのスレッドがロックを持ったまま panic して poisoned になっていても、そのまま中身を使う。
/// 辞書への操作はどれも 1 回の insert・remove・get で終わり、途中で止まっても辞書が半端な状態で残らないため。
/// `unwrap()` にすると、一度 poisoned になった後は辞書を触るリクエストが全部 panic し、
/// プロセスは生きたまま配信も視聴もできなくなる
pub fn lock(dict: &ResourcesDict) -> MutexGuard<'_, HashMap<String, Resources>> {
    dict.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 視聴用 ID から、配信 ID とリソースを探す
pub fn find_by_stream_id<'a>(
    dict: &'a mut HashMap<String, Resources>,
    stream_id: &str,
) -> Option<(&'a String, &'a mut Resources)> {
    dict.iter_mut().find(|(_, r)| r.stream_id == stream_id)
}

/// Router に渡すコーデック（Node 版の `codecs.ts` と同じ）
pub fn media_codecs() -> Vec<RtpCodecCapability> {
    vec![
        RtpCodecCapability::Audio {
            mime_type: MimeTypeAudio::Opus,
            preferred_payload_type: Some(111),
            clock_rate: NonZeroU32::new(48000).unwrap(),
            channels: NonZeroU8::new(2).unwrap(),
            parameters: RtpCodecParametersParameters::default(),
            rtcp_feedback: vec![],
        },
        RtpCodecCapability::Video {
            mime_type: MimeTypeVideo::H264,
            preferred_payload_type: Some(107),
            clock_rate: NonZeroU32::new(90000).unwrap(),
            parameters: RtpCodecParametersParameters::from([
                ("packetization-mode", 1_u32.into()),
                ("profile-level-id", "42e01f".into()),
                ("level-asymmetry-allowed", 1_u32.into()),
            ]),
            rtcp_feedback: vec![],
        },
        RtpCodecCapability::Video {
            mime_type: MimeTypeVideo::Vp8,
            preferred_payload_type: Some(96),
            clock_rate: NonZeroU32::new(90000).unwrap(),
            parameters: RtpCodecParametersParameters::default(),
            rtcp_feedback: vec![],
        },
    ]
}

pub struct MediaConfig {
    pub announced_ip: Option<String>,
    pub webrtc_port: u16,
    pub dtls_cert: Option<PathBuf>,
    pub dtls_key: Option<PathBuf>,
}

impl MediaConfig {
    pub fn from_env() -> Self {
        let get = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        Self {
            announced_ip: get("ANNOUNCED_IP"),
            webrtc_port: get("WEBRTC_PORT")
                .and_then(|v| v.parse().ok())
                .unwrap_or(44400),
            dtls_cert: get("DTLS_CERT").map(PathBuf::from),
            dtls_key: get("DTLS_KEY").map(PathBuf::from),
        }
    }
}

/// worker と WebRtcServer を作る（Node 版の `resources.ts` の起動時の処理）
///
/// `WorkerManager` は worker を動かすスレッドを持つので、呼び出し側で生かしておく。
pub async fn create_worker_and_server(
    manager: &WorkerManager,
    config: &MediaConfig,
) -> Result<(Worker, WebRtcServer), Box<dyn std::error::Error>> {
    let mut settings = WorkerSettings::default();
    settings.log_level = WorkerLogLevel::Warn;
    settings.log_tags = vec![
        WorkerLogTag::Info,
        WorkerLogTag::Ice,
        WorkerLogTag::Dtls,
        WorkerLogTag::Rtp,
        WorkerLogTag::Rtcp,
    ];
    settings.rtc_port_range = 44400..=44410;
    // 片方だけ指定されたときは、Node 版の mediasoup と同じく証明書を自動で作る側に倒す
    if let (Some(certificate), Some(private_key)) = (&config.dtls_cert, &config.dtls_key) {
        settings.dtls_files = Some(WorkerDtlsFiles {
            certificate: certificate.clone(),
            private_key: private_key.clone(),
        });
    }

    let worker = manager.create_worker(settings).await?;
    tracing::info!("worker created");

    let listen_info = |protocol| ListenInfo {
        protocol,
        ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        announced_address: config.announced_ip.clone(),
        expose_internal_ip: false,
        port: Some(config.webrtc_port),
        port_range: None,
        flags: None,
        send_buffer_size: None,
        recv_buffer_size: None,
    };
    let listen_infos =
        WebRtcServerListenInfos::new(listen_info(Protocol::Udp)).insert(listen_info(Protocol::Tcp));
    let server = worker
        .create_webrtc_server(WebRtcServerOptions::new(listen_infos))
        .await?;

    Ok((worker, server))
}

/// videmus の設定で WebRtcTransport を作る（Node 版の `createWebRtcTransport`）
pub async fn create_webrtc_transport(
    router: &Router,
    server: &WebRtcServer,
) -> Result<WebRtcTransport, mediasoup::worker::RequestError> {
    let mut options = WebRtcTransportOptions::new_with_server(server.clone());
    options.enable_udp = true;
    options.enable_tcp = true;
    options.prefer_udp = true;
    let transport = router.create_webrtc_transport(options).await?;
    tracing::info!(transport_id = %transport.id(), "WebRTC transport created");
    Ok(transport)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ロックを持ったまま panic して poisoned になっても、辞書を使い続けられる
    #[test]
    fn lock_survives_poison() {
        let dict: ResourcesDict = Mutex::default();
        let poisoned = std::thread::scope(|s| {
            s.spawn(|| {
                let _guard = dict.lock().unwrap();
                panic!("ロックを持ったまま panic する");
            })
            .join()
        });
        assert!(poisoned.is_err());
        assert!(dict.is_poisoned());
        assert!(lock(&dict).is_empty());
    }

    /// Router の RTP の能力が、Node 版の mediasoup と同じ JSON になるか（ブラウザの mediasoup-client が読む）。
    /// `MEDIA_CAPS_OUT` を指定すると、その JSON をファイルに書き出す（Node 版との突き合わせ用）
    #[tokio::test]
    async fn router_rtp_capabilities_json() {
        let manager = WorkerManager::new();
        let worker = manager
            .create_worker(WorkerSettings::default())
            .await
            .unwrap();
        let router = worker
            .create_router(RouterOptions::new(media_codecs()))
            .await
            .unwrap();
        let json = serde_json::to_value(router.rtp_capabilities()).unwrap();
        if let Ok(path) = std::env::var("MEDIA_CAPS_OUT") {
            std::fs::write(path, serde_json::to_string_pretty(&json).unwrap()).unwrap();
        }
        let h264 = json["codecs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["mimeType"] == "video/H264")
            .unwrap();
        assert_eq!(h264["kind"], "video");
        assert_eq!(h264["preferredPayloadType"], 107);
        assert_eq!(h264["parameters"]["packetization-mode"], 1);
        assert_eq!(h264["parameters"]["profile-level-id"], "42e01f");
    }
}
