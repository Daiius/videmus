//! 動いているサーバがどのコミットから作られたか（prd/05 §4）。`GET /version` が返す。
//!
//! Node 版の `media-server/src/lib/buildVersion.ts` と同じ規則で読む。値はイメージのビルド引数
//! （GIT_COMMIT / BUILD_TIME / GIT_DIRTY）を Dockerfile の最終ステージで ENV に入れたもの。
//! 未指定・読めない値は `unknown`。

use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;

pub const UNKNOWN: &str = "unknown";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildVersion {
    /// コミットの SHA（40 桁・小文字）。分からなければ `unknown`
    pub commit: String,
    /// ビルド日時（ISO 8601・UTC・ミリ秒つき。JS の `toISOString()` と同じ形）。分からなければ `unknown`
    pub built_at: String,
    /// 追跡しているファイルに未コミットの変更がある状態でビルドしたか
    pub dirty: bool,
}

/// 40 桁の SHA なら小文字にして返す。短縮形や空は `unknown`（どのコミットか言い切れないため）。
pub fn normalize_commit(value: Option<&str>) -> String {
    let v = value.unwrap_or("").trim().to_ascii_lowercase();
    if v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit()) {
        v
    } else {
        UNKNOWN.to_string()
    }
}

/// RFC 3339 の日時として読めれば UTC の `YYYY-MM-DDTHH:MM:SS.mmmZ` に揃える。読めなければ `unknown`。
///
/// Node 版は `Date.parse` で読むので、それより受け付ける形が狭い。ビルドで渡すのは
/// `date -u +%Y-%m-%dT%H:%M:%SZ` の形だけなので、そこは同じ結果になる。
pub fn normalize_built_at(value: Option<&str>) -> String {
    let v = value.unwrap_or("").trim();
    let Ok(t) = OffsetDateTime::parse(v, &Rfc3339) else {
        return UNKNOWN.to_string();
    };
    let utc = t.to_offset(time::UtcOffset::UTC);
    let fmt =
        format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z");
    utc.format(&fmt).unwrap_or_else(|_| UNKNOWN.to_string())
}

/// `true` / `1` だけを dirty とみなす。
pub fn parse_dirty(value: Option<&str>) -> bool {
    matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("true" | "1")
    )
}

pub fn build_version_from_env() -> BuildVersion {
    let get = |name: &str| std::env::var(name).ok();
    BuildVersion {
        commit: normalize_commit(get("GIT_COMMIT").as_deref()),
        built_at: normalize_built_at(get("BUILD_TIME").as_deref()),
        dirty: parse_dirty(get("GIT_DIRTY").as_deref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit() {
        let sha = "0123456789ABCDEF0123456789abcdef01234567";
        assert_eq!(normalize_commit(Some(sha)), sha.to_ascii_lowercase());
        assert_eq!(
            normalize_commit(Some(&format!(" {sha}\n"))),
            sha.to_ascii_lowercase()
        );
        assert_eq!(normalize_commit(Some("0123456")), UNKNOWN);
        assert_eq!(normalize_commit(Some("")), UNKNOWN);
        assert_eq!(normalize_commit(None), UNKNOWN);
        assert_eq!(normalize_commit(Some(&"g".repeat(40))), UNKNOWN);
    }

    #[test]
    fn built_at() {
        assert_eq!(
            normalize_built_at(Some("2026-12-04T13:55:00Z")),
            "2026-12-04T13:55:00.000Z"
        );
        assert_eq!(
            normalize_built_at(Some("2026-12-04T22:55:00+09:00")),
            "2026-12-04T13:55:00.000Z"
        );
        assert_eq!(normalize_built_at(Some("not a date")), UNKNOWN);
        assert_eq!(normalize_built_at(Some("")), UNKNOWN);
        assert_eq!(normalize_built_at(None), UNKNOWN);
    }

    #[test]
    fn dirty() {
        assert!(parse_dirty(Some("true")));
        assert!(parse_dirty(Some(" TRUE ")));
        assert!(parse_dirty(Some("1")));
        assert!(!parse_dirty(Some("false")));
        assert!(!parse_dirty(Some("yes")));
        assert!(!parse_dirty(None));
    }

    #[test]
    fn serializes_like_node() {
        let v = BuildVersion {
            commit: UNKNOWN.into(),
            built_at: UNKNOWN.into(),
            dirty: false,
        };
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"commit":"unknown","builtAt":"unknown","dirty":false}"#
        );
    }
}
