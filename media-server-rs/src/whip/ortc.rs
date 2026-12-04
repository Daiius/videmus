//! offer の RTP の能力の取り出しと、Router の能力との突き合わせ。
//!
//! mediasoup-client 3.26.0 の `handlers/sdp/commonUtils`（`extractRtpCapabilities`）と
//! `ortc`（`getExtendedRtpCapabilities`・`getSendingRtpParameters`・`getSendingRemoteRtpParameters`）を写したもの。
//! offer には mediasoup が知らないコーデックや拡張も載るので、mediasoup の型ではなく文字列のまま扱う。

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value as Json, json};

use super::sdp::{self, Value};

/// コーデックのパラメータ（JS のオブジェクトと同じく、キーの並びを保つ）
pub type Params = Vec<(String, Value)>;

fn param<'a>(params: &'a Params, key: &str) -> Option<&'a Value> {
    params.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn set_param(params: &mut Params, key: &str, value: Value) {
    match params.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value,
        None => params.push((key.to_owned(), value)),
    }
}

fn remove_param(params: &mut Params, key: &str) {
    params.retain(|(k, _)| k != key);
}

#[derive(Debug, Clone, PartialEq)]
pub struct Feedback {
    pub kind: String,
    pub parameter: Option<String>,
}

impl Feedback {
    fn parameter_is_falsy(&self) -> bool {
        self.parameter.as_deref().is_none_or(str::is_empty)
    }
}

#[derive(Debug, Clone)]
pub struct Codec {
    pub kind: String,
    pub mime_type: String,
    pub preferred_payload_type: Option<Value>,
    pub clock_rate: Option<Value>,
    pub channels: Option<Value>,
    pub parameters: Params,
    pub rtcp_feedback: Vec<Feedback>,
}

#[derive(Debug, Clone)]
pub struct HeaderExtension {
    pub kind: String,
    pub uri: String,
    pub preferred_id: Option<Value>,
    pub preferred_encrypt: bool,
    pub direction: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Capabilities {
    pub codecs: Vec<Codec>,
    pub header_extensions: Vec<HeaderExtension>,
}

fn is_rtx(mime_type: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^.+/rtx$").unwrap());
    RE.is_match(mime_type)
}

/// JSON の値を、sdp-transform の値と同じ形（数値か文字列か）にする
fn json_value(v: &Json) -> Option<Value> {
    match v {
        Json::Number(n) => Some(Value::Num(n.to_string())),
        Json::String(s) => Some(Value::Str(s.clone())),
        _ => None,
    }
}

impl Capabilities {
    /// Router の RTP の能力（mediasoup が返す JSON）から作る
    pub fn from_router(caps: &Json) -> Self {
        let codecs = caps["codecs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| Codec {
                kind: c["kind"].as_str().unwrap_or_default().to_owned(),
                mime_type: c["mimeType"].as_str().unwrap_or_default().to_owned(),
                preferred_payload_type: json_value(&c["preferredPayloadType"]),
                clock_rate: json_value(&c["clockRate"]),
                channels: json_value(&c["channels"]),
                parameters: c["parameters"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(k, v)| Some((k.clone(), json_value(v)?)))
                    .collect(),
                rtcp_feedback: c["rtcpFeedback"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| Feedback {
                        kind: f["type"].as_str().unwrap_or_default().to_owned(),
                        parameter: f["parameter"].as_str().map(str::to_owned),
                    })
                    .collect(),
            })
            .collect();
        let header_extensions = caps["headerExtensions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| HeaderExtension {
                kind: e["kind"].as_str().unwrap_or_default().to_owned(),
                uri: e["uri"].as_str().unwrap_or_default().to_owned(),
                preferred_id: json_value(&e["preferredId"]),
                preferred_encrypt: e["preferredEncrypt"].as_bool().unwrap_or(false),
                direction: e["direction"].as_str().map(str::to_owned),
            })
            .collect();
        Self {
            codecs,
            header_extensions,
        }
    }

    /// offer の SDP から取り出す（`extractRtpCapabilities`）
    pub fn from_offer(session: &sdp::Session) -> Self {
        // payload type をキーにしたコーデックの一覧。同じキーは値だけ上書きし、位置は最初のまま
        let mut codecs: Vec<(String, Codec)> = Vec::new();
        // 種類と ID をキーにした拡張の一覧
        let mut exts: Vec<(String, HeaderExtension)> = Vec::new();
        fn upsert<T>(list: &mut Vec<(String, T)>, key: String, value: T) {
            match list.iter_mut().find(|(k, _)| *k == key) {
                Some((_, v)) => *v = value,
                None => list.push((key, value)),
            }
        }

        for m in &session.media {
            let kind = m.kind.as_str();
            if kind != "audio" && kind != "video" {
                continue;
            }
            for rtp in &m.rtp {
                let codec = Codec {
                    kind: kind.to_owned(),
                    mime_type: format!("{kind}/{}", rtp.codec),
                    preferred_payload_type: Some(rtp.payload.clone()),
                    clock_rate: rtp.rate.clone(),
                    channels: rtp.encoding.clone(),
                    parameters: vec![],
                    rtcp_feedback: vec![],
                };
                upsert(&mut codecs, rtp.payload.as_str().to_owned(), codec);
            }
            for fmtp in &m.fmtp {
                let mut parameters = sdp::parse_params(&fmtp.config);
                let Some((_, codec)) = codecs.iter_mut().find(|(k, _)| k == fmtp.payload.as_str())
                else {
                    continue;
                };
                // profile-level-id は文字列にする
                if let Some((_, v)) = parameters.iter_mut().find(|(k, _)| k == "profile-level-id") {
                    *v = Value::Str(v.as_str().to_owned());
                }
                codec.parameters = parameters;
            }
            for fb in &m.rtcp_fb {
                let feedback = Feedback {
                    kind: fb.kind.clone(),
                    parameter: fb.subtype.clone().filter(|s| !s.is_empty()),
                };
                if fb.payload != "*" {
                    if let Some((_, codec)) = codecs.iter_mut().find(|(k, _)| *k == fb.payload) {
                        codec.rtcp_feedback.push(feedback);
                    }
                } else {
                    for (_, codec) in codecs.iter_mut() {
                        if codec.kind == kind && !is_rtx(&codec.mime_type) {
                            codec.rtcp_feedback.push(feedback.clone());
                        }
                    }
                }
            }
            for ext in &m.ext {
                if ext.encrypt_uri {
                    continue;
                }
                let e = HeaderExtension {
                    kind: kind.to_owned(),
                    uri: ext.uri.clone(),
                    preferred_id: Some(ext.value.clone()),
                    preferred_encrypt: false,
                    direction: None,
                };
                upsert(&mut exts, format!("{kind}:{}", ext.value.as_str()), e);
            }
        }
        Self {
            codecs: codecs.into_iter().map(|(_, c)| c).collect(),
            header_extensions: exts.into_iter().map(|(_, e)| e).collect(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExtendedCodec {
    pub kind: String,
    pub mime_type: String,
    pub clock_rate: Option<Value>,
    pub channels: Option<Value>,
    pub local_payload_type: Option<Value>,
    pub local_rtx_payload_type: Option<Value>,
    pub remote_payload_type: Option<Value>,
    pub remote_rtx_payload_type: Option<Value>,
    pub local_parameters: Params,
    pub remote_parameters: Params,
    pub rtcp_feedback: Vec<Feedback>,
}

#[derive(Debug, Clone)]
pub struct ExtendedHeaderExtension {
    pub kind: String,
    pub uri: String,
    pub send_id: Option<Value>,
    pub encrypt: bool,
    pub direction: String,
}

#[derive(Debug, Clone, Default)]
pub struct ExtendedCapabilities {
    pub codecs: Vec<ExtendedCodec>,
    pub header_extensions: Vec<ExtendedHeaderExtension>,
}

/// JS の `?? 0` と `!==` で比べる（数値の 0 を既定にする）
fn param_or_zero(params: &Params, key: &str) -> Value {
    param(params, key)
        .cloned()
        .unwrap_or(Value::Num("0".into()))
}

/// h264-profile-level-id の `isLevelAsymmetryAllowed`（`true`・`1`・`'1'`）
fn level_asymmetry_allowed(params: &Params) -> bool {
    matches!(param(params, "level-asymmetry-allowed"), Some(v) if v.as_str() == "1")
}

/// `profile-level-id` の文字列。無い・空（JS で偽）なら None（既定の値として扱う）
fn profile_level_id(params: &Params) -> Option<&str> {
    param(params, "profile-level-id")
        .filter(|v| !v.is_falsy())
        .map(Value::as_str)
}

/// `matchCodecs(a, b, { strict: true, modify: true })`。一致したら true を返し、H264 の
/// profile-level-id を answer の値に書き換える（両方の codec を書き換えるのも JS と同じ）
fn match_codecs_strict(a: &mut Codec, b: &mut Codec) -> bool {
    let a_mime = a.mime_type.to_lowercase();
    if a_mime != b.mime_type.to_lowercase()
        || a.clock_rate != b.clock_rate
        || a.channels != b.channels
    {
        return false;
    }
    match a_mime.as_str() {
        "video/h264" => {
            if param_or_zero(&a.parameters, "packetization-mode")
                != param_or_zero(&b.parameters, "packetization-mode")
            {
                return false;
            }
            let (a_id, b_id) = (
                profile_level_id(&a.parameters),
                profile_level_id(&b.parameters),
            );
            let Some((a_parsed, b_parsed)) = h264_profile_level_id::is_same_profile(a_id, b_id)
            else {
                return false;
            };
            // 両方に profile-level-id が無ければ、answer にも付けない
            let selected = if a_id.is_none() && b_id.is_none() {
                None
            } else {
                match h264_profile_level_id::generate_profile_level_id_for_answer(
                    Some(a_parsed),
                    level_asymmetry_allowed(&a.parameters),
                    Some(b_parsed),
                    level_asymmetry_allowed(&b.parameters),
                ) {
                    Ok(id) => Some(id.to_string()),
                    Err(_) => return false,
                }
            };
            for params in [&mut a.parameters, &mut b.parameters] {
                match &selected {
                    Some(id) => set_param(params, "profile-level-id", Value::Str(id.clone())),
                    None => remove_param(params, "profile-level-id"),
                }
            }
        }
        "video/vp9"
            if param_or_zero(&a.parameters, "profile-id")
                != param_or_zero(&b.parameters, "profile-id") =>
        {
            return false;
        }
        _ => {}
    }
    true
}

/// `reduceRtcpFeedback(a, b)`: a の並びで、b にもあるもの（b の側の値）を返す
fn reduce_rtcp_feedback(a: &Codec, b: &Codec) -> Vec<Feedback> {
    a.rtcp_feedback
        .iter()
        .filter_map(|a_fb| {
            b.rtcp_feedback
                .iter()
                .find(|b_fb| {
                    b_fb.kind == a_fb.kind
                        && (b_fb.parameter == a_fb.parameter
                            || (b_fb.parameter_is_falsy() && a_fb.parameter_is_falsy()))
                })
                .cloned()
        })
        .collect()
}

/// `getExtendedRtpCapabilities(local, remote, preferLocalCodecsOrder = true)`。
/// local は offer、remote は Router。remote の codec は突き合わせで書き換わる（JS と同じく、後の突き合わせに効く）
pub fn get_extended_rtp_capabilities(
    local: &mut Capabilities,
    remote: &mut Capabilities,
) -> ExtendedCapabilities {
    let mut extended = ExtendedCapabilities::default();

    for li in 0..local.codecs.len() {
        if is_rtx(&local.codecs[li].mime_type) {
            continue;
        }
        let local_codec = &mut local.codecs[li];
        let Some(ri) = remote
            .codecs
            .iter_mut()
            .position(|rc| match_codecs_strict(rc, local_codec))
        else {
            continue;
        };
        let remote_codec = &remote.codecs[ri];
        extended.codecs.push(ExtendedCodec {
            kind: local_codec.kind.clone(),
            mime_type: local_codec.mime_type.clone(),
            clock_rate: local_codec.clock_rate.clone(),
            channels: local_codec.channels.clone(),
            local_payload_type: local_codec.preferred_payload_type.clone(),
            local_rtx_payload_type: None,
            remote_payload_type: remote_codec.preferred_payload_type.clone(),
            remote_rtx_payload_type: None,
            local_parameters: local_codec.parameters.clone(),
            remote_parameters: remote_codec.parameters.clone(),
            rtcp_feedback: reduce_rtcp_feedback(local_codec, remote_codec),
        });
    }

    // RTX: apt が元のコーデックの payload type（数値として一致）のもの
    let apt_is = |codec: &Codec, pt: &Option<Value>| {
        is_rtx(&codec.mime_type)
            && matches!((param(&codec.parameters, "apt"), pt), (Some(Value::Num(a)), Some(Value::Num(p))) if a == p)
    };
    for ec in &mut extended.codecs {
        let local_rtx = local
            .codecs
            .iter()
            .find(|c| apt_is(c, &ec.local_payload_type));
        let remote_rtx = remote
            .codecs
            .iter()
            .find(|c| apt_is(c, &ec.remote_payload_type));
        if let (Some(l), Some(r)) = (local_rtx, remote_rtx) {
            ec.local_rtx_payload_type = l.preferred_payload_type.clone();
            ec.remote_rtx_payload_type = r.preferred_payload_type.clone();
        }
    }

    for remote_ext in &remote.header_extensions {
        let Some(local_ext) = local.header_extensions.iter().find(|l| {
            !(!l.kind.is_empty() && !remote_ext.kind.is_empty() && l.kind != remote_ext.kind)
                && l.uri == remote_ext.uri
        }) else {
            continue;
        };
        let direction = match remote_ext.direction.as_deref() {
            Some("recvonly") => "sendonly",
            Some("sendonly") => "recvonly",
            Some("inactive") => "inactive",
            _ => "sendrecv",
        };
        extended.header_extensions.push(ExtendedHeaderExtension {
            kind: remote_ext.kind.clone(),
            uri: remote_ext.uri.clone(),
            send_id: local_ext.preferred_id.clone(),
            encrypt: local_ext.preferred_encrypt,
            direction: direction.to_owned(),
        });
    }
    extended
}

/// RTP のパラメータ（JS のオブジェクトの写し。produce に渡すものと、answer に書くもの）
#[derive(Debug, Clone)]
pub struct RtpParams {
    pub mid: Option<String>,
    pub codecs: Vec<RtpCodec>,
    pub header_extensions: Vec<RtpExt>,
    pub encodings: Vec<(u32, Option<u32>)>,
    pub cname: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RtpCodec {
    pub mime_type: String,
    pub payload_type: Option<Value>,
    pub clock_rate: Option<Value>,
    pub channels: Option<Value>,
    pub parameters: Params,
    pub rtcp_feedback: Vec<Feedback>,
}

#[derive(Debug, Clone)]
pub struct RtpExt {
    pub uri: String,
    pub id: Option<Value>,
    pub encrypt: bool,
}

const TRANSPORT_CC: &str =
    "http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01";
const ABS_SEND_TIME: &str = "http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time";

/// `getSendingRtpParameters`（`remote = false`）と `getSendingRemoteRtpParameters`（`remote = true`）
pub fn get_sending_rtp_parameters(
    kind: &str,
    extended: &ExtendedCapabilities,
    remote: bool,
) -> RtpParams {
    let mut codecs = Vec::new();
    for ec in extended.codecs.iter().filter(|c| c.kind == kind) {
        codecs.push(RtpCodec {
            mime_type: ec.mime_type.clone(),
            payload_type: ec.local_payload_type.clone(),
            clock_rate: ec.clock_rate.clone(),
            channels: ec.channels.clone(),
            parameters: if remote {
                ec.remote_parameters.clone()
            } else {
                ec.local_parameters.clone()
            },
            rtcp_feedback: ec.rtcp_feedback.clone(),
        });
        if let Some(rtx_pt) = ec.local_rtx_payload_type.clone().filter(|v| !v.is_falsy()) {
            codecs.push(RtpCodec {
                mime_type: format!("{}/rtx", ec.kind),
                payload_type: Some(rtx_pt),
                clock_rate: ec.clock_rate.clone(),
                channels: None,
                parameters: vec![(
                    "apt".into(),
                    ec.local_payload_type
                        .clone()
                        .unwrap_or(Value::Str(String::new())),
                )],
                rtcp_feedback: vec![],
            });
        }
    }
    let header_extensions: Vec<RtpExt> = extended
        .header_extensions
        .iter()
        .filter(|e| {
            (e.kind.is_empty() || e.kind == kind)
                && (e.direction == "sendrecv" || e.direction == "sendonly")
        })
        .map(|e| RtpExt {
            uri: e.uri.clone(),
            id: e.send_id.clone(),
            encrypt: e.encrypt,
        })
        .collect();

    if remote {
        // Transport-CC があればそれを、無ければ REMB を使う
        let has = |uri: &str| header_extensions.iter().any(|e| e.uri == uri);
        let drop: &[&str] = if has(TRANSPORT_CC) {
            &["goog-remb"]
        } else if has(ABS_SEND_TIME) {
            &["transport-cc"]
        } else {
            &["transport-cc", "goog-remb"]
        };
        for codec in &mut codecs {
            codec
                .rtcp_feedback
                .retain(|fb| !drop.contains(&fb.kind.as_str()));
        }
    }

    RtpParams {
        mid: None,
        codecs,
        header_extensions,
        encodings: vec![],
        cname: None,
    }
}

impl RtpParams {
    /// mediasoup の `RtpParameters` の JSON（Node 版が produce に渡すものと同じ形）
    pub fn to_json(&self) -> Json {
        let value = |v: &Value| match v {
            Value::Num(s) => s
                .parse::<u64>()
                .map(Json::from)
                .or_else(|_| s.parse::<f64>().map(Json::from))
                .unwrap_or_else(|_| Json::from(s.as_str())),
            Value::Str(s) => Json::from(s.as_str()),
        };
        let opt = |v: &Option<Value>| v.as_ref().map(value).unwrap_or(Json::Null);
        let codecs: Vec<Json> = self
            .codecs
            .iter()
            .map(|c| {
                let mut o = json!({
                    "mimeType": c.mime_type,
                    "payloadType": opt(&c.payload_type),
                    "clockRate": opt(&c.clock_rate),
                    "parameters": c.parameters.iter().map(|(k, v)| (k.clone(), value(v))).collect::<serde_json::Map<_, _>>(),
                    "rtcpFeedback": c.rtcp_feedback.iter().map(|f| {
                        let mut fb = json!({ "type": f.kind });
                        if let Some(p) = &f.parameter { fb["parameter"] = json!(p); }
                        fb
                    }).collect::<Vec<_>>(),
                });
                if let Some(ch) = &c.channels {
                    o["channels"] = value(ch);
                }
                o
            })
            .collect();
        let exts: Vec<Json> = self
            .header_extensions
            .iter()
            .map(|e| json!({ "uri": e.uri, "id": opt(&e.id), "encrypt": e.encrypt, "parameters": {} }))
            .collect();
        let encodings: Vec<Json> = self
            .encodings
            .iter()
            .map(|(ssrc, rtx)| match rtx {
                Some(r) => json!({ "ssrc": ssrc, "rtx": { "ssrc": r } }),
                None => json!({ "ssrc": ssrc }),
            })
            .collect();
        // mediasoup（Node 版も）は、省いた reducedSize を true として扱う
        let mut rtcp = json!({ "reducedSize": true });
        if let Some(c) = &self.cname {
            rtcp["cname"] = json!(c);
        }
        let mut o = json!({
            "codecs": codecs,
            "headerExtensions": exts,
            "encodings": encodings,
            "rtcp": rtcp,
        });
        if let Some(mid) = &self.mid {
            o["mid"] = json!(mid);
        }
        o
    }
}
