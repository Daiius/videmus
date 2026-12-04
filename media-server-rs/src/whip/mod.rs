//! WHIP の offer から、answer の SDP と、producer に渡す RTP のパラメータを作る。
//!
//! Node 版の `media-server/src/lib/postWhip.ts` が mediasoup-client の部品（`ortc`・`commonUtils`・
//! `unifiedPlanUtils`・`RemoteSdp`）で行っている処理を写したもの。結果は Node 版と同じになるようにし、
//! `tests/whip/` の正解（Node 版のライブラリで作ったもの）と突き合わせて確かめる。
//!
//! 手順は 2 段に分ける（mediasoup の呼び出しを挟むため）:
//! 1. [`Plan::new`]: offer を読み、Router の能力と突き合わせる（Transport は要らない）
//! 2. [`Plan::answer`]: 作った Transport の ICE・DTLS の値を入れて answer の SDP を書く

mod ortc;
mod sdp;

use mediasoup::prelude::*;
use serde_json::{Value as Json, json};

use self::ortc::{Capabilities, RtpParams};
use self::sdp::{Answer, AnswerMedia, Candidate, Fingerprint, Value};

/// answer の `o=` の名前（Node 版は `mediasoup-client-v3.26.0` が入る）
pub const SDP_USERNAME: &str = "videmus-media-server";

const DEPENDENCY_DESCRIPTOR: &str =
    "https://aomediacodec.github.io/av1-rtp-spec/#dependency-descriptor-rtp-header-extension";

#[derive(Debug)]
pub struct WhipError(pub String);

impl std::fmt::Display for WhipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WhipError {}

fn err(message: impl Into<String>) -> WhipError {
    WhipError(message.into())
}

/// m= セクションごとの結果
struct Section {
    kind: MediaKind,
    /// producer に渡す RTP のパラメータ
    send: RtpParams,
    /// answer の m= セクション（ICE と DTLS の値は [`Plan::answer`] で入れる）
    answer: AnswerMedia,
}

/// offer と Router の能力を突き合わせた結果
pub struct Plan {
    /// offer の DTLS のパラメータ（Transport の connect に渡す）
    pub dtls_parameters: DtlsParameters,
    sections: Vec<Section>,
}

/// answer に入れる Transport の値
pub struct TransportInfo<'a> {
    pub ice_parameters: &'a IceParameters,
    pub ice_candidates: &'a [IceCandidate],
    pub dtls_parameters: &'a DtlsParameters,
}

impl Plan {
    pub fn new(
        offer: &str,
        router_capabilities: &RtpCapabilitiesFinalized,
    ) -> Result<Self, WhipError> {
        let session = sdp::parse(offer);
        let mut local = Capabilities::from_offer(&session);
        let router_json =
            serde_json::to_value(router_capabilities).map_err(|e| err(e.to_string()))?;
        let mut remote = Capabilities::from_router(&router_json);
        let dtls_parameters = extract_dtls_parameters(&session)?;
        let extended = ortc::get_extended_rtp_capabilities(&mut local, &mut remote);

        let mut sections = Vec::new();
        for offer_media in &session.media {
            let kind = match offer_media.kind.as_str() {
                "audio" => MediaKind::Audio,
                "video" => MediaKind::Video,
                other => return Err(err(format!("unsupported media section: {other}"))),
            };
            let mut send = ortc::get_sending_rtp_parameters(&offer_media.kind, &extended, false);
            let mut answer_params =
                ortc::get_sending_rtp_parameters(&offer_media.kind, &extended, true);

            let mid = offer_media
                .mid
                .clone()
                .ok_or_else(|| err("a=mid is missing in the offer"))?;
            send.mid = Some(mid.clone());
            send.cname = Some(get_cname(offer_media));
            send.encodings = get_rtp_encodings(offer_media, send.codecs.len())?;

            let answer = answer_media(offer_media, &mid, &mut send, &mut answer_params)?;
            if send.codecs.is_empty() {
                // Node 版は produce が失敗して 500 になる
                return Err(err(format!(
                    "no codec in the offer is supported for {}",
                    offer_media.kind
                )));
            }
            sections.push(Section { kind, send, answer });
        }
        Ok(Self {
            dtls_parameters,
            sections,
        })
    }

    /// producer に渡す RTP のパラメータ（m= セクションの順）
    pub fn producer_parameters(&self) -> Result<Vec<(MediaKind, RtpParameters)>, WhipError> {
        self.sections
            .iter()
            .map(|s| {
                let params: RtpParameters = serde_json::from_value(s.send.to_json())
                    .map_err(|e| err(format!("invalid RTP parameters for producer: {e}")))?;
                Ok((s.kind, params))
            })
            .collect()
    }

    /// answer の SDP
    pub fn answer(&self, transport: &TransportInfo<'_>) -> Result<String, WhipError> {
        let fingerprints = serde_json::to_value(&transport.dtls_parameters.fingerprints)
            .map_err(|e| err(e.to_string()))?;
        // 最後の指紋を使う（mediasoup-client と同じ）
        let fingerprint = fingerprints
            .as_array()
            .and_then(|f| f.last())
            .map(|f| Fingerprint {
                kind: f["algorithm"].as_str().unwrap_or_default().to_owned(),
                hash: f["value"].as_str().unwrap_or_default().to_owned(),
            });
        let candidates: Vec<Candidate> = transport
            .ice_candidates
            .iter()
            .map(|c| {
                let j = serde_json::to_value(c).unwrap_or(Json::Null);
                Candidate {
                    foundation: c.foundation.clone(),
                    transport: j["protocol"].as_str().unwrap_or_default().to_owned(),
                    priority: u64::from(c.priority),
                    ip: c.address.clone(),
                    port: c.port,
                    kind: j["type"].as_str().unwrap_or_default().to_owned(),
                    tcptype: j["tcpType"].as_str().map(str::to_owned),
                }
            })
            .collect();

        let media = self
            .sections
            .iter()
            .map(|s| AnswerMedia {
                // Transport の DTLS の役割を client にした値（setup:active）
                setup: "active".into(),
                ice_ufrag: transport.ice_parameters.username_fragment.clone(),
                ice_pwd: transport.ice_parameters.password.clone(),
                candidates: candidates
                    .iter()
                    .map(|c| Candidate {
                        foundation: c.foundation.clone(),
                        transport: c.transport.clone(),
                        priority: c.priority,
                        ip: c.ip.clone(),
                        port: c.port,
                        kind: c.kind.clone(),
                        tcptype: c.tcptype.clone(),
                    })
                    .collect(),
                ..s.answer.clone()
            })
            .collect();
        Ok(Answer {
            username: SDP_USERNAME.into(),
            ice_lite: transport.ice_parameters.ice_lite == Some(true),
            fingerprint,
            media,
        }
        .write())
    }
}

/// `extractDtlsParameters`: セッションの a=setup・a=fingerprint、無ければ最初の閉じていない m= セクションのもの
fn extract_dtls_parameters(session: &sdp::Session) -> Result<DtlsParameters, WhipError> {
    let mut setup = session.setup.clone();
    let mut fingerprint = session.fingerprint.clone();
    if (setup.is_none() || fingerprint.is_none())
        && let Some(m) = session.media.iter().find(|m| !m.is_closed())
    {
        setup = setup.or_else(|| m.setup.clone());
        fingerprint = fingerprint.or_else(|| m.fingerprint.clone());
    }
    let setup = setup.ok_or_else(|| err("no a=setup found at SDP session or media level"))?;
    let fingerprint =
        fingerprint.ok_or_else(|| err("no a=fingerprint found at SDP session or media level"))?;
    let role = match setup.as_str() {
        "active" => "client",
        "passive" => "server",
        "actpass" => "auto",
        other => return Err(err(format!("unsupported a=setup: {other}"))),
    };
    serde_json::from_value(json!({
        "role": role,
        "fingerprints": [{ "algorithm": fingerprint.kind, "value": fingerprint.hash }],
    }))
    .map_err(|e| err(format!("invalid DTLS parameters in the offer: {e}")))
}

/// `getCname`: 最初の `a=ssrc:<id> cname:<値>` の値。無ければ空
fn get_cname(m: &sdp::Media) -> String {
    m.ssrcs
        .iter()
        .find(|s| s.attribute == "cname")
        .and_then(|s| s.value.clone())
        .unwrap_or_default()
}

/// `getRtpEncodings`: SSRC ごとの encoding。FID の組があれば RTX の SSRC を付ける（コーデックが 2 つ以上のときだけ）
fn get_rtp_encodings(
    m: &sdp::Media,
    num_codecs: usize,
) -> Result<Vec<(u32, Option<u32>)>, WhipError> {
    let mut ssrcs: Vec<u32> = Vec::new();
    for line in &m.ssrcs {
        if line.id.is_falsy() {
            continue;
        }
        if let Some(id) = line.id.as_u32().filter(|id| !ssrcs.contains(id)) {
            ssrcs.push(id);
        }
    }
    if ssrcs.is_empty() {
        return Err(err("no a=ssrc lines found"));
    }
    let mut pairs: Vec<(u32, Option<u32>)> = Vec::new();
    for group in m.ssrc_groups.iter().filter(|g| g.semantics == "FID") {
        let mut it = group
            .ssrcs
            .split_whitespace()
            .map(|s| s.parse::<u32>().ok());
        let (Some(Some(ssrc)), rtx) = (it.next(), it.next().flatten()) else {
            continue;
        };
        if ssrcs.contains(&ssrc) {
            ssrcs.retain(|s| *s != ssrc && Some(*s) != rtx);
            match pairs.iter_mut().find(|(s, _)| *s == ssrc) {
                Some(p) => p.1 = rtx,
                None => pairs.push((ssrc, rtx)),
            }
        }
    }
    pairs.extend(ssrcs.into_iter().map(|s| (s, None)));
    Ok(pairs
        .into_iter()
        .map(|(ssrc, rtx)| (ssrc, rtx.filter(|r| *r != 0 && num_codecs > 1)))
        .collect())
}

/// `RemoteAnswerMediaSection`（codecOptions は `{}`）。Opus の NACK を外す処理は、offer の側（producer に渡す値）も書き換える
fn answer_media(
    offer: &sdp::Media,
    mid: &str,
    send: &mut RtpParams,
    answer: &mut RtpParams,
) -> Result<AnswerMedia, WhipError> {
    let u8_of = |v: &Option<Value>| {
        v.as_ref()
            .and_then(Value::as_u32)
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(|| err(format!("invalid payload type: {v:?}")))
    };
    let mut rtp = Vec::new();
    let mut fmtp = Vec::new();
    let mut rtcp_fb = Vec::new();
    for codec in &mut answer.codecs {
        let pt = u8_of(&codec.payload_type)?;
        let name = codec
            .mime_type
            .split_once('/')
            .map(|(_, n)| n.to_owned())
            .ok_or_else(|| err("invalid codec.mimeType"))?;
        let rate = codec
            .clock_rate
            .as_ref()
            .and_then(Value::as_u32)
            .ok_or_else(|| err("invalid clock rate"))?;
        let channels = codec
            .channels
            .as_ref()
            .and_then(Value::as_u32)
            .filter(|c| *c > 1);
        rtp.push((pt, name, rate, channels));

        let lower = codec.mime_type.to_lowercase();
        if lower == "audio/opus" || lower == "audio/multiopus" {
            // opusNack を指定していないので、Opus の NACK（パラメータ無し）を外す
            let keep = |fb: &ortc::Feedback| {
                fb.kind != "nack" || fb.parameter.as_deref().is_some_and(|p| !p.is_empty())
            };
            if let Some(offer_codec) = send
                .codecs
                .iter_mut()
                .find(|c| c.payload_type == codec.payload_type)
            {
                offer_codec.rtcp_feedback.retain(keep);
            }
            codec.rtcp_feedback.retain(keep);
        }

        let config = codec
            .parameters
            .iter()
            .map(|(k, v)| format!("{k}={}", v.as_str()))
            .collect::<Vec<_>>()
            .join(";");
        if !config.is_empty() {
            fmtp.push((pt, config));
        }
        for fb in &codec.rtcp_feedback {
            rtcp_fb.push((pt, fb.kind.clone(), fb.parameter.clone()));
        }
    }

    let mut ext = Vec::new();
    for e in &answer.header_extensions {
        if !offer.ext.iter().any(|o| o.uri == e.uri) {
            continue;
        }
        let id =
            e.id.as_ref()
                .and_then(Value::as_u32)
                .and_then(|n| u16::try_from(n).ok())
                .ok_or_else(|| err("invalid header extension id"))?;
        ext.push((id, e.uri.clone()));
    }
    // Dependency Descriptor は、mediasoup が扱えるコーデック（AV1・H264）があるときだけ残す
    if !rtp
        .iter()
        .any(|(_, name, _, _)| matches!(name.to_lowercase().as_str(), "av1" | "h264"))
    {
        ext.retain(|(_, uri)| uri != DEPENDENCY_DESCRIPTOR);
    }

    let recv_rids = || {
        offer
            .rids
            .iter()
            .filter(|r| r.direction == "send")
            .map(|r| sdp::Rid {
                id: r.id.clone(),
                direction: "recv".into(),
            })
            .collect::<Vec<_>>()
    };
    let (simulcast, simulcast_03, rids) = if let Some(s) = &offer.simulcast {
        (
            Some(sdp::Simulcast {
                dir1: "recv".into(),
                list1: s.list1.clone(),
            }),
            None,
            recv_rids(),
        )
    } else if let Some(v) = &offer.simulcast_03 {
        (None, Some(v.replace("send", "recv")), recv_rids())
    } else {
        (None, None, vec![])
    };

    Ok(AnswerMedia {
        kind: offer.kind.clone(),
        protocol: offer.protocol.clone(),
        mid: mid.to_owned(),
        rtp,
        fmtp,
        rtcp_fb,
        ext,
        extmap_allow_mixed: offer.extmap_allow_mixed,
        setup: String::new(),
        ice_ufrag: String::new(),
        ice_pwd: String::new(),
        candidates: vec![],
        rids,
        simulcast,
        simulcast_03,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// `tests/whip/` の offer ごとに、Node 版のライブラリで作った正解（generate.mjs）と突き合わせる
    #[test]
    fn matches_node_golden() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/whip");
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        let router: RtpCapabilitiesFinalized =
            serde_json::from_str(&read("router-rtp-capabilities.json")).unwrap();
        let mut transport: Json = serde_json::from_str(&read("transport.json")).unwrap();
        // ICE のパスワードは usernameFragment と同じ値にする（generate.mjs と同じ。ファイルには置かない）
        transport["iceParameters"]["password"] =
            transport["iceParameters"]["usernameFragment"].clone();
        let ice_parameters: IceParameters =
            serde_json::from_value(transport["iceParameters"].clone()).unwrap();
        let ice_candidates: Vec<IceCandidate> =
            serde_json::from_value(transport["iceCandidates"].clone()).unwrap();
        let dtls_parameters: DtlsParameters =
            serde_json::from_value(transport["dtlsParameters"].clone()).unwrap();
        let info = TransportInfo {
            ice_parameters: &ice_parameters,
            ice_candidates: &ice_candidates,
            dtls_parameters: &dtls_parameters,
        };

        let mut offers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".sdp") && !n.ends_with(".answer.sdp"))
            .map(|n| n.trim_end_matches(".sdp").to_owned())
            .collect();
        offers.sort();
        assert!(offers.len() >= 3, "正解の offer が見つからない");

        for name in offers {
            let result = Plan::new(&read(&format!("{name}.sdp")), &router);
            if dir.join(format!("{name}.error.txt")).exists() {
                assert!(result.is_err(), "{name}: Node 版は失敗するのに成功した");
                continue;
            }
            let plan = result.unwrap_or_else(|e| panic!("{name}: {e}"));

            let expected_answer = read(&format!("{name}.answer.sdp"))
                .replace("o=mediasoup-client-v3.26.0 ", &format!("o={SDP_USERNAME} "));
            assert_eq!(
                plan.answer(&info).unwrap(),
                expected_answer,
                "{name}: answer"
            );

            let golden: Json =
                serde_json::from_str(&read(&format!("{name}.produce.json"))).unwrap();
            let expected_dtls: DtlsParameters =
                serde_json::from_value(golden["dtlsParameters"].clone()).unwrap();
            assert_eq!(
                serde_json::to_value(&plan.dtls_parameters).unwrap(),
                serde_json::to_value(&expected_dtls).unwrap(),
                "{name}: DTLS"
            );
            let producers = plan.producer_parameters().unwrap();
            let expected = golden["producers"].as_array().unwrap();
            assert_eq!(producers.len(), expected.len(), "{name}: producers");
            for ((kind, params), exp) in producers.iter().zip(expected) {
                let exp_kind: MediaKind = serde_json::from_value(exp["kind"].clone()).unwrap();
                // Node 版の mediasoup は、省いた reducedSize を true として扱う
                let mut exp_json = exp["rtpParameters"].clone();
                exp_json["rtcp"]["reducedSize"] = json!(true);
                let exp_params: RtpParameters = serde_json::from_value(exp_json).unwrap();
                assert_eq!(*kind, exp_kind, "{name}: kind");
                assert_eq!(
                    serde_json::to_value(params).unwrap(),
                    serde_json::to_value(&exp_params).unwrap(),
                    "{name}: producer の RTP のパラメータ ({kind:?})"
                );
            }
        }
    }
}
