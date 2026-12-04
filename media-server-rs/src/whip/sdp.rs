//! SDP の読み取り（offer）と書き出し（answer）。
//!
//! Node 版は offer を sdp-transform 2.15 で読み、answer を mediasoup-client が使う sdp-transform 3.0 で書く。
//! ここでは WHIP の処理が使う項目だけを、それと同じ規則で扱う:
//! - 読み取り: 行ごとに、sdp-transform の文法の並び順で最初に当てはまる規則を使う（使わない規則も、
//!   先に当てはまって行を「横取り」するものは並べておく）。値の数値化（`toIntIfInt`）は、
//!   文字列の形を保ったまま「数値として扱うか」だけを覚える（[`Value`]）
//! - 書き出し: sdp-transform の文法の並び順（`a=` 行の種類の順）と書式で書く

use std::sync::LazyLock;

use regex::Regex;

/// sdp-transform が数値に変える値（`String(Number(v)) === v`）か、文字列のままの値か。
/// どちらも元の文字列を持つ（数値の文字列は、JS の `String(n)` と同じ形になっているものだけ）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Num(String),
    Str(String),
}

impl Value {
    /// sdp-transform の `toIntIfInt` と同じ判定
    pub fn parse(v: &str) -> Self {
        if is_js_canonical_number(v) {
            Value::Num(v.to_owned())
        } else {
            Value::Str(v.to_owned())
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Value::Num(s) | Value::Str(s) => s,
        }
    }

    /// JS の真偽値として偽か（`''`・`0`）
    pub fn is_falsy(&self) -> bool {
        match self {
            Value::Num(s) => s == "0",
            Value::Str(s) => s.is_empty(),
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        match self {
            Value::Num(s) => s.parse().ok(),
            Value::Str(_) => None,
        }
    }
}

/// `String(Number(v)) === v` になる文字列か。
/// 整数（先頭に 0 を付けない・`-0` を除く）と、末尾が 0 でない小数を、有効桁 15 までで認める
fn is_js_canonical_number(v: &str) -> bool {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^-?(0|[1-9][0-9]*)(\.[0-9]*[1-9])?$").unwrap());
    if !RE.is_match(v) || v == "-0" {
        return false;
    }
    v.bytes().filter(u8::is_ascii_digit).count() <= 15
}

#[derive(Debug, Clone, Default)]
pub struct Session {
    pub setup: Option<String>,
    pub fingerprint: Option<Fingerprint>,
    pub media: Vec<Media>,
}

#[derive(Debug, Clone)]
pub struct Fingerprint {
    pub kind: String,
    pub hash: String,
}

#[derive(Debug, Clone, Default)]
pub struct Media {
    /// `m=` の種類（audio・video・application など）
    pub kind: String,
    pub port: Option<Value>,
    pub protocol: String,
    pub mid: Option<String>,
    pub setup: Option<String>,
    pub fingerprint: Option<Fingerprint>,
    pub rtp: Vec<Rtpmap>,
    pub fmtp: Vec<Fmtp>,
    pub rtcp_fb: Vec<RtcpFb>,
    pub ext: Vec<Extmap>,
    pub extmap_allow_mixed: bool,
    pub ssrcs: Vec<Ssrc>,
    pub ssrc_groups: Vec<SsrcGroup>,
    pub rids: Vec<Rid>,
    pub simulcast: Option<Simulcast>,
    pub simulcast_03: Option<String>,
}

impl Media {
    /// 閉じた m= セクション（port が 0）か
    pub fn is_closed(&self) -> bool {
        matches!(&self.port, Some(Value::Num(p)) if p == "0")
    }
}

#[derive(Debug, Clone)]
pub struct Rtpmap {
    pub payload: Value,
    pub codec: String,
    pub rate: Option<Value>,
    pub encoding: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct Fmtp {
    pub payload: Value,
    pub config: String,
}

#[derive(Debug, Clone)]
pub struct RtcpFb {
    pub payload: String,
    pub kind: String,
    pub subtype: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Extmap {
    pub value: Value,
    pub encrypt_uri: bool,
    pub uri: String,
}

#[derive(Debug, Clone)]
pub struct Ssrc {
    pub id: Value,
    pub attribute: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SsrcGroup {
    pub semantics: String,
    pub ssrcs: String,
}

#[derive(Debug, Clone)]
pub struct Rid {
    pub id: String,
    pub direction: String,
}

#[derive(Debug, Clone)]
pub struct Simulcast {
    pub dir1: String,
    pub list1: String,
}

/// 規則の名前（sdp-transform の文法の name / push）
#[derive(Clone, Copy, PartialEq)]
enum Rule {
    Rtp,
    Fmtp,
    RtcpFbTrrInt,
    RtcpFb,
    Ext,
    ExtmapAllowMixed,
    Setup,
    Mid,
    Fingerprint,
    Ssrcs,
    SsrcGroups,
    Rids,
    Simulcast,
    Simulcast03,
    /// 使わない規則（先に当てはまって行を横取りするので、順番を保つために並べる）
    Other,
}

/// sdp-transform 2.15 の `a=` の文法のうち、ここで使う規則と、それより前にあって行を横取りしうる規則。
/// 並び順は文法と同じ（最初に当てはまった規則が使われる）。`\w` は JS と同じく ASCII に限る
static A_RULES: LazyLock<Vec<(Rule, Regex)>> = LazyLock::new(|| {
    let r = |rule, pattern: String| (rule, Regex::new(&pattern).unwrap());
    vec![
        r(
            Rule::Rtp,
            r"^rtpmap:([0-9]*) ([0-9A-Za-z_\-.]*)(?:\s*/([0-9]*)(?:\s*/(\S*))?)?".into(),
        ),
        r(Rule::Fmtp, r"^fmtp:([0-9]*) ([\S| ]*)".into()),
        r(Rule::Other, r"^control:(.*)".into()),
        r(Rule::Other, r"^rtcp:([0-9]*)".into()),
        r(
            Rule::RtcpFbTrrInt,
            r"^rtcp-fb:(\*|[0-9]*) trr-int ([0-9]*)".into(),
        ),
        r(
            Rule::RtcpFb,
            r"^rtcp-fb:(\*|[0-9]*) ([0-9A-Za-z_\-]*)(?: ([0-9A-Za-z_\-]*))?".into(),
        ),
        r(
            Rule::Ext,
            r"^extmap:([0-9]+)(?:/([0-9A-Za-z_]+))?(?: (urn:ietf:params:rtp-hdrext:encrypt))? (\S*)(?: (\S*))?"
                .into(),
        ),
        r(Rule::ExtmapAllowMixed, r"^(extmap-allow-mixed)".into()),
        r(Rule::Other, r"^crypto:([0-9]*) ([0-9A-Za-z_]*) (\S*)".into()),
        r(Rule::Setup, r"^setup:([0-9A-Za-z_]*)".into()),
        r(Rule::Other, r"^connection:(new|existing)".into()),
        r(Rule::Mid, r"^mid:([^\s]*)".into()),
        r(Rule::Other, r"^msid:(.*)".into()),
        r(Rule::Other, r"^ptime:([0-9]*(?:\.[0-9]*)*)".into()),
        r(Rule::Other, r"^maxptime:([0-9]*(?:\.[0-9]*)*)".into()),
        r(
            Rule::Other,
            r"^(sendrecv|recvonly|sendonly|inactive)".into(),
        ),
        r(Rule::Other, r"^(ice-lite)".into()),
        r(Rule::Other, r"^ice-ufrag:(\S*)".into()),
        r(Rule::Other, r"^ice-pwd:(\S*)".into()),
        r(Rule::Fingerprint, r"^fingerprint:(\S*) (\S*)".into()),
        r(Rule::Other, r"^candidate:".into()),
        r(Rule::Other, r"^(end-of-candidates)".into()),
        r(Rule::Other, r"^remote-candidates:(.*)".into()),
        r(Rule::Other, r"^ice-options:(\S*)".into()),
        r(
            Rule::Ssrcs,
            r"^ssrc:([0-9]*) ([0-9A-Za-z_\-]*)(?::(.*))?".into(),
        ),
        r(
            Rule::SsrcGroups,
            r"^ssrc-group:([\x21\x23\x24\x25\x26\x27\x2A\x2B\x2D\x2E0-9A-Za-z_]*) (.*)".into(),
        ),
        r(Rule::Other, r"^msid-semantic:\s?(\S*) (\S*)".into()),
        r(Rule::Other, r"^group:(\S*) (.*)".into()),
        r(Rule::Other, r"^(rtcp-mux)".into()),
        r(Rule::Other, r"^(rtcp-rsize)".into()),
        r(Rule::Other, r"^sctpmap:([\S| ]*)".into()),
        r(Rule::Other, r"^x-google-flag:([^\s]*)".into()),
        r(
            Rule::Rids,
            r"^rid:([0-9A-Za-z_]+) ([0-9A-Za-z_]+)(?: ([\S| ]*))?".into(),
        ),
        r(Rule::Other, r"^imageattr:".into()),
        r(
            Rule::Simulcast,
            r"^simulcast:(send|recv) ([a-zA-Z0-9\-_~;,]+)(?:\s?(send|recv) ([a-zA-Z0-9\-_~;,]+))?$"
                .into(),
        ),
        r(Rule::Simulcast03, r"^simulcast:[\s\t]+([\S+\s\t]+)$".into()),
    ]
});

/// SDP を読む（sdp-transform の `parse` のうち、WHIP の処理が使う項目）
pub fn parse(sdp: &str) -> Session {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\r\n|\r|\n").unwrap());
    static M_LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([0-9A-Za-z_]*) ([0-9]*) ([0-9A-Za-z_/]*)(?: (.*))?").unwrap()
    });

    let mut session = Session::default();
    let mut in_media = false;
    for line in LINE.split(sdp) {
        let bytes = line.as_bytes();
        if bytes.len() < 2 || !bytes[0].is_ascii_lowercase() || bytes[1] != b'=' {
            continue;
        }
        let content = &line[2..];
        match bytes[0] {
            b'm' => {
                let mut media = Media::default();
                if let Some(c) = M_LINE.captures(content) {
                    media.kind = c[1].to_owned();
                    media.port = Some(Value::parse(&c[2]));
                    media.protocol = c[3].to_owned();
                }
                session.media.push(media);
                in_media = true;
            }
            b'a' => {
                let Some((rule, c)) = A_RULES
                    .iter()
                    .find_map(|(rule, re)| re.captures(content).map(|c| (*rule, c)))
                else {
                    continue;
                };
                let get = |i: usize| c.get(i).map(|m| m.as_str().to_owned());
                if !in_media {
                    match rule {
                        Rule::Setup => session.setup = get(1),
                        Rule::Fingerprint => {
                            session.fingerprint = Some(Fingerprint {
                                kind: get(1).unwrap_or_default(),
                                hash: get(2).unwrap_or_default(),
                            })
                        }
                        _ => {}
                    }
                    continue;
                }
                let media = session.media.last_mut().unwrap();
                match rule {
                    Rule::Rtp => media.rtp.push(Rtpmap {
                        payload: Value::parse(&c[1]),
                        codec: c[2].to_owned(),
                        rate: c.get(3).map(|m| Value::parse(m.as_str())),
                        encoding: c.get(4).map(|m| Value::parse(m.as_str())),
                    }),
                    Rule::Fmtp => media.fmtp.push(Fmtp {
                        payload: Value::parse(&c[1]),
                        config: c[2].to_owned(),
                    }),
                    Rule::RtcpFb => media.rtcp_fb.push(RtcpFb {
                        payload: c[1].to_owned(),
                        kind: c[2].to_owned(),
                        subtype: get(3),
                    }),
                    Rule::Ext => media.ext.push(Extmap {
                        value: Value::parse(&c[1]),
                        encrypt_uri: c.get(3).is_some(),
                        uri: c[4].to_owned(),
                    }),
                    Rule::ExtmapAllowMixed => media.extmap_allow_mixed = true,
                    Rule::Setup => media.setup = get(1),
                    Rule::Mid => media.mid = get(1),
                    Rule::Fingerprint => {
                        media.fingerprint = Some(Fingerprint {
                            kind: get(1).unwrap_or_default(),
                            hash: get(2).unwrap_or_default(),
                        })
                    }
                    Rule::Ssrcs => media.ssrcs.push(Ssrc {
                        id: Value::parse(&c[1]),
                        attribute: c[2].to_owned(),
                        value: get(3),
                    }),
                    Rule::SsrcGroups => media.ssrc_groups.push(SsrcGroup {
                        semantics: c[1].to_owned(),
                        ssrcs: c[2].to_owned(),
                    }),
                    Rule::Rids => media.rids.push(Rid {
                        id: c[1].to_owned(),
                        direction: c[2].to_owned(),
                    }),
                    Rule::Simulcast => {
                        media.simulcast = Some(Simulcast {
                            dir1: c[1].to_owned(),
                            list1: c[2].to_owned(),
                        })
                    }
                    Rule::Simulcast03 => media.simulcast_03 = get(1),
                    Rule::RtcpFbTrrInt | Rule::Other => {}
                }
            }
            _ => {}
        }
    }
    session
}

/// `a=fmtp` の値を読む（sdp-transform の `parseParams`）。同じキーは後の値で上書きし、位置は最初のまま
pub fn parse_params(config: &str) -> Vec<(String, Value)> {
    static SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r";\s?").unwrap());
    let mut params: Vec<(String, Value)> = Vec::new();
    for expr in SEP.split(config) {
        // `expr.split(/=(.+)/, 2)`: 最初の `=` の後に 1 文字以上あれば、キーと値に分ける
        let Some((key, value)) = expr.split_once('=').filter(|(_, v)| !v.is_empty()) else {
            // 値の無いキーは、JS では undefined の値になる（JSON や answer には出ない）。ここでは捨てる
            continue;
        };
        let value = Value::parse(value);
        match params.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value,
            None => params.push((key.to_owned(), value)),
        }
    }
    params
}

/// answer の SDP（mediasoup-client の `RemoteSdp` が組み立てるもの）
pub struct Answer {
    pub username: String,
    pub ice_lite: bool,
    /// a=fingerprint（DTLS のパラメータの最後の指紋）
    pub fingerprint: Option<Fingerprint>,
    pub media: Vec<AnswerMedia>,
}

#[derive(Clone)]
pub struct AnswerMedia {
    pub kind: String,
    pub protocol: String,
    pub mid: String,
    pub rtp: Vec<(u8, String, u32, Option<u32>)>,
    pub fmtp: Vec<(u8, String)>,
    pub rtcp_fb: Vec<(u8, String, Option<String>)>,
    pub ext: Vec<(u16, String)>,
    pub extmap_allow_mixed: bool,
    pub setup: String,
    pub ice_ufrag: String,
    pub ice_pwd: String,
    pub candidates: Vec<Candidate>,
    pub rids: Vec<Rid>,
    pub simulcast: Option<Simulcast>,
    pub simulcast_03: Option<String>,
}

#[derive(Clone)]
pub struct Candidate {
    pub foundation: String,
    pub transport: String,
    pub priority: u64,
    pub ip: String,
    pub port: u16,
    pub kind: String,
    pub tcptype: Option<String>,
}

impl Answer {
    /// sdp-transform 3.0 の `write` と同じ並びと書式で書く（`getSdp()` は版を 1 つ上げるので sessionVersion は 1）
    pub fn write(&self) -> String {
        let mut out: Vec<String> = vec![
            "v=0".into(),
            format!("o={} 10000 1 IN IP4 0.0.0.0", self.username),
            "s=-".into(),
            "t=0 0".into(),
        ];
        // セッションの a= 行（文法の順: icelite, fingerprint, iceOptions, msidSemantic, groups）
        if self.ice_lite {
            out.push("a=ice-lite".into());
        }
        if let Some(fp) = &self.fingerprint {
            out.push(format!("a=fingerprint:{} {}", fp.kind, fp.hash));
        }
        out.push("a=ice-options:ice2".into());
        if self.fingerprint.is_some() {
            out.push("a=msid-semantic: WMS *".into());
            let mids: Vec<&str> = self.media.iter().map(|m| m.mid.as_str()).collect();
            out.push(format!("a=group:BUNDLE {}", mids.join(" ")));
        }
        for m in &self.media {
            let payloads: Vec<String> = m.rtp.iter().map(|r| r.0.to_string()).collect();
            out.push(format!(
                "m={} 7 {} {}",
                m.kind,
                m.protocol,
                payloads.join(" ")
            ));
            out.push("c=IN IP4 127.0.0.1".into());
            for (payload, codec, rate, encoding) in &m.rtp {
                out.push(match encoding {
                    Some(e) => format!("a=rtpmap:{payload} {codec}/{rate}/{e}"),
                    None => format!("a=rtpmap:{payload} {codec}/{rate}"),
                });
            }
            for (payload, config) in &m.fmtp {
                out.push(format!("a=fmtp:{payload} {config}"));
            }
            for (payload, kind, subtype) in &m.rtcp_fb {
                out.push(match subtype {
                    Some(s) => format!("a=rtcp-fb:{payload} {kind} {s}"),
                    None => format!("a=rtcp-fb:{payload} {kind}"),
                });
            }
            for (value, uri) in &m.ext {
                out.push(format!("a=extmap:{value} {uri}"));
            }
            if m.extmap_allow_mixed {
                out.push("a=extmap-allow-mixed".into());
            }
            out.push(format!("a=setup:{}", m.setup));
            out.push(format!("a=mid:{}", m.mid));
            out.push("a=recvonly".into());
            out.push(format!("a=ice-ufrag:{}", m.ice_ufrag));
            out.push(format!("a=ice-pwd:{}", m.ice_pwd));
            for c in &m.candidates {
                let mut line = format!(
                    "a=candidate:{} 1 {} {} {} {} typ {}",
                    c.foundation, c.transport, c.priority, c.ip, c.port, c.kind
                );
                if let Some(t) = &c.tcptype {
                    line.push_str(&format!(" tcptype {t}"));
                }
                out.push(line);
            }
            out.push("a=end-of-candidates".into());
            out.push("a=ice-options:renomination".into());
            out.push("a=rtcp-mux".into());
            out.push("a=rtcp-rsize".into());
            for rid in &m.rids {
                out.push(format!("a=rid:{} {}", rid.id, rid.direction));
            }
            if let Some(s) = &m.simulcast {
                out.push(format!("a=simulcast:{} {}", s.dir1, s.list1));
            }
            if let Some(v) = &m.simulcast_03 {
                out.push(format!("a=simulcast: {v}"));
            }
        }
        out.join("\r\n") + "\r\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_int_if_int() {
        assert_eq!(Value::parse("96"), Value::Num("96".into()));
        assert_eq!(Value::parse("0"), Value::Num("0".into()));
        assert_eq!(Value::parse("1.5"), Value::Num("1.5".into()));
        assert_eq!(Value::parse("096"), Value::Str("096".into()));
        assert_eq!(Value::parse("1.50"), Value::Str("1.50".into()));
        assert_eq!(Value::parse("-0"), Value::Str("-0".into()));
        assert_eq!(Value::parse("42e01f"), Value::Str("42e01f".into()));
        assert_eq!(Value::parse(""), Value::Str("".into()));
    }

    #[test]
    fn params() {
        let p = parse_params("minptime=10;useinbandfec=1; stereo=1;x;a=b=c;minptime=20");
        assert_eq!(
            p,
            vec![
                ("minptime".into(), Value::Num("20".into())),
                ("useinbandfec".into(), Value::Num("1".into())),
                ("stereo".into(), Value::Num("1".into())),
                ("a".into(), Value::Str("b=c".into())),
            ]
        );
    }

    #[test]
    fn trr_int_is_not_rtcp_fb() {
        let s = parse(
            "v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\na=rtcp-fb:96 trr-int 100\r\na=rtcp-fb:96 nack pli\r\n",
        );
        let fb = &s.media[0].rtcp_fb;
        assert_eq!(fb.len(), 1);
        assert_eq!(fb[0].subtype.as_deref(), Some("pli"));
    }
}
