//! The 360 account owner signs in on the provider's page. Only talk to the
//! two fixed Jia endpoints. Never evaluate scripts from the camera list.
use super::Device;
use reqwest::{Client, RequestBuilder, header};
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use url::Url;
use uuid::Uuid;

const SESSION_LIMIT: usize = 16 * 1024;
const LIST: &str = "https://my.jia.360.cn/web/myList";
const NETWORK: &str = "无法连接 360 摄像机服务，请检查网络。";
const LOGIN: &str = "无法获取 360 设备列表，请在官网完成验证后重新登录。";
const PLAY: &str = "360 未提供可用的网页直播，请检查设备在线状态、固件和播放权限。";

pub(super) fn session(input: &str) -> Result<String, String> {
    if input.len() > SESSION_LIMIT || input.chars().any(char::is_control) {
        return Err(LOGIN.into());
    }
    let mut fields = std::collections::BTreeMap::new();
    for pair in input.split(';') {
        if let Some((key, value)) = pair.trim().split_once('=')
            && matches!(key, "Q" | "T" | "sid" | "jia_web_sid")
            && !value.is_empty()
            && value.is_ascii()
        {
            fields.entry(key).or_insert(value);
        }
    }
    if !fields.contains_key("Q") && !fields.contains_key("T") {
        return Err(LOGIN.into());
    }
    if let Some(&sid) = fields.get("jia_web_sid") {
        fields.entry("sid").or_insert(sid);
    }
    let normalized = fields
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    // Adding the sid alias must never produce an unreadable saved login.
    if normalized.len() > SESSION_LIMIT {
        return Err(LOGIN.into());
    }
    Ok(normalized)
}

fn client() -> Result<Client, String> {
    Client::builder()
        .https_only(true)
        .user_agent(crate::browser::DESKTOP_USER_AGENT.trim())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| NETWORK.into())
}

/// An unparsable page (maintenance, rate limiting, or a site change) is
/// not proof of logout. Only an explicit challenge invalidates the vault.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ListError {
    Expired,
    Network,
    Invalid,
}

impl ListError {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Expired => "360 登录已过期，请重新登录。",
            Self::Network => NETWORK,
            Self::Invalid => LOGIN,
        }
    }
}

fn response_status(status: reqwest::StatusCode, location: Option<&str>) -> Result<(), ListError> {
    if status.is_success() {
        return Ok(());
    }
    if status == reqwest::StatusCode::UNAUTHORIZED
        || (status.is_redirection()
            && location.is_some_and(|target| {
                Url::parse(LIST)
                    .and_then(|base| base.join(target))
                    .is_ok_and(|url| {
                        url.scheme() == "https"
                            && url.port().is_none()
                            && url.username().is_empty()
                            && url.password().is_none()
                            && matches!(url.host_str(), Some("login.360.cn" | "passport.360.cn"))
                    })
            }))
    {
        return Err(ListError::Expired);
    }
    Err(ListError::Network)
}

async fn send(request: RequestBuilder, cookie: &str) -> Result<String, ListError> {
    let mut auth = header::HeaderValue::from_str(cookie).map_err(|_| ListError::Invalid)?;
    auth.set_sensitive(true);
    let mut response = request
        .header(header::COOKIE, auth)
        .header(header::REFERER, LIST)
        .send()
        .await
        .map_err(|_| ListError::Network)?;
    response_status(
        response.status(),
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|h| h.to_str().ok()),
    )?;
    let mut body = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(|_| ListError::Network)? {
        if body.len() + bytes.len() > 4 * 1024 * 1024 {
            return Err(ListError::Invalid);
        }
        body.extend_from_slice(&bytes);
    }
    String::from_utf8(body).map_err(|_| ListError::Invalid)
}

fn field<'a>(row: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .filter_map(|k| row[*k].as_str())
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn parse_list(body: &str) -> Result<Vec<Device>, String> {
    let data = body
        .split("__ipcs_data")
        .skip(1)
        .find_map(|rest| {
            let json = rest.trim_start().strip_prefix('=')?.trim_start();
            serde_json::Deserializer::from_str(json)
                .into_iter::<Vec<Value>>()
                .next()?
                .ok()
        })
        .or_else(|| {
            let mut v = serde_json::from_str::<Value>(body).ok()?;
            if !matches!(&v["errorCode"], n if n==0 || n=="0") {
                return None;
            }
            serde_json::from_value(v["devices"].take()).ok()
        })
        .ok_or(LOGIN)?;
    let mut unique = HashSet::new();
    let mut devices = Vec::new();
    for row in data {
        let serial = field(&row, &["sn", "serial", "device_sn", "deviceSn"]);
        if !(4..=128).contains(&serial.len())
            || !serial
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !unique.insert(serial.to_owned())
        {
            continue;
        }
        let name = field(&row, &["title", "name", "deviceName", "alias", "remark"]);
        let model = field(
            &row,
            &[
                "model",
                "device_model",
                "deviceModel",
                "product_model",
                "product_name",
            ],
        );
        let offline =
            matches!(&row["online"], v if v==false || v==0 || v=="0" || v=="false" || v=="offline");
        devices.push(Device {
            id: format!("qh-{}", Uuid::new_v4().simple()),
            sn: serial.to_owned(),
            name: if name.is_empty() || name == serial {
                format!("摄像机 {}", devices.len() + 1)
            } else {
                name.chars().take(80).collect()
            },
            model: model.chars().take(48).collect(),
            offline,
            product: None,
            ptz: false,
        });
    }
    Ok(devices)
}

pub(super) async fn devices(cookie: &str) -> Result<Vec<Device>, ListError> {
    let request = client().map_err(|_| ListError::Network)?.get(LIST);
    parse_list(&send(request, cookie).await?).map_err(|_| ListError::Invalid)
}

#[derive(serde::Serialize)]
pub(super) struct Play {
    src: String,
    key: String,
}

pub(super) fn play_info(response: &str) -> Result<Play, String> {
    let data: Value = serde_json::from_str(response).map_err(|_| PLAY)?;
    if data["errorCode"] != 0 && data["errorCode"] != "0" {
        return Err(PLAY.into());
    }
    let raw = field(&data, &["flashUrl"]);
    let src = if raw.is_empty() {
        let relay = field(&data, &["relayStream"]);
        if relay.is_empty()
            || !relay
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        {
            return Err(PLAY.into());
        }
        format!("https://flv-live.jia.360.cn/live_jia_personal/{relay}.flv")
    } else if raw.starts_with("//") {
        format!("https:{raw}")
    } else {
        raw.to_owned()
    };
    let mut url = Url::parse(&src).map_err(|_| PLAY)?;
    if !url.host_str().is_some_and(|h| h.ends_with(".jia.360.cn"))
        || !matches!(url.scheme(), "http" | "https")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || src.len() > 8192
    {
        return Err(PLAY.into());
    }
    url.set_scheme("https").map_err(|_| PLAY)?;
    let key = field(&data, &["playKey"]);
    if key.len() > 4096 {
        return Err(PLAY.into());
    }
    Ok(Play {
        src: url.into(),
        key: key.into(),
    })
}

pub(super) async fn play(cookie: &str, sn: &str) -> Result<Play, String> {
    let client = client()?;
    play_from(|host| {
        let task = format!("task_{}", chrono::Utc::now().timestamp_millis());
        let query = [
            ("sn", sn),
            ("mode", "1"),
            ("timePoint", "0"),
            ("taskid", &task),
            ("from", "mpc_smart_har"),
        ];
        let request = client
            .post(format!("https://{host}/app/playV2"))
            .query(&query)
            .body("");
        send(request, cookie)
    })
    .await
}

async fn play_from<F: Future<Output = Result<String, ListError>>>(
    mut request: impl FnMut(&'static str) -> F,
) -> Result<Play, String> {
    let mut last = ListError::Invalid;
    for host in ["q5.jia.360.cn", "my.jia.360.cn"] {
        match request(host)
            .await
            .and_then(|body| play_info(&body).map_err(|_| ListError::Invalid))
        {
            Ok(play) => return Ok(play),
            // A failed fallback must not hide a login challenge and trigger endless retries.
            Err(_) if last == ListError::Expired => (),
            Err(error) => last = error,
        }
    }
    Err(match last {
        ListError::Invalid => PLAY,
        other => other.message(),
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_login_challenge_survives_a_failed_fallback_but_allows_a_working_stream() {
        let valid = || Ok(r#"{"errorCode":0,"relayStream":"stream_1"}"#.to_owned());
        for fallback in [Err(ListError::Network), Ok("invalid".to_owned()), valid()] {
            let works = fallback == valid();
            let mut replies = [Err(ListError::Expired), fallback].into_iter();
            let result = play_from(|_| std::future::ready(replies.next().unwrap())).await;
            if works {
                assert!(result.unwrap().src.ends_with("/stream_1.flv"));
            } else {
                assert_eq!(result.err().unwrap(), ListError::Expired.message());
            }
        }
    }

    #[test]
    fn only_round_trippable_session_fields_are_accepted() {
        let cookie = session("Q=ok; jia_web_sid=test==; ignored=value").unwrap();
        assert_eq!(session(&cookie).unwrap(), cookie);
        let long = format!("Q=ok; jia_web_sid={}", "x".repeat(SESSION_LIMIT / 2));
        assert!(session(&long).is_err());
    }

    #[test]
    fn only_an_explicit_sign_in_challenge_invalidates_a_saved_session() {
        use reqwest::StatusCode;
        assert_eq!(
            response_status(StatusCode::UNAUTHORIZED, None),
            Err(ListError::Expired)
        );
        for target in ["https://login.360.cn/login", "//passport.360.cn/auth"] {
            assert_eq!(
                response_status(StatusCode::FOUND, Some(target)),
                Err(ListError::Expired)
            );
        }
        for target in [
            "https://login.360.cn.invalid/login",
            "http://login.360.cn/",
            "https://passport.360.cn@other.invalid/",
            "/maintenance",
        ] {
            assert_eq!(
                response_status(StatusCode::FOUND, Some(target)),
                Err(ListError::Network)
            );
        }
        for code in [
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::FORBIDDEN,
            StatusCode::BAD_GATEWAY,
        ] {
            assert_eq!(response_status(code, None), Err(ListError::Network));
        }
    }

    #[test]
    fn d816_aliases_and_status_are_not_credentials_or_offline_flags() {
        let html = r#"<script>window.__ipcs_data = [{"deviceSn":"A12345","deviceModel":"D816","title":"门]口","status":0},{"sn":"A12345"},{"sn":"BAD&sn=1"},{"serial":"S1234","online":false}];window.untrusted()</script>"#;
        let rows = parse_list(html).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].model, "D816");
        assert_eq!(rows[0].name, "门]口");
        assert!(!rows[0].offline && rows[1].offline);
        assert!(!serde_json::to_string(&rows).unwrap().contains("A12345"));
        assert!(parse_list("login page").is_err());
        assert!(parse_list("window.__ipcs_data = fetch('xxx')").is_err());
        assert!(
            parse_list(r#"{"errorCode":0,"devices":[]}"#)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            session("Q=q; untrusted=value; jia_web_sid=z==").unwrap(),
            "Q=q; jia_web_sid=z==; sid=z=="
        );
        assert!(session("sid=invalid").is_err());
        assert!(session("T=abc\r\nX: y").is_err());
    }

    #[test]
    fn only_provider_streams_over_tls_and_no_server_error_leaks() {
        let p = play_info(
            r#"{"errorCode":"0","flashUrl":"http://flv-live.jia.360.cn/path?x=1","playKey":"ok"}"#,
        )
        .unwrap();
        assert_eq!(p.src, "https://flv-live.jia.360.cn/path?x=1");
        assert_eq!(p.key, "ok");
        assert!(
            play_info(r#"{"errorCode":0,"relayStream":"stream_1"}"#)
                .unwrap()
                .src
                .ends_with("/stream_1.flv")
        );
        for url in [
            "http://127.0.0.1",
            "//test.jia.360.cn.evil.org",
            "file:///a",
            "https://a@b.jia.360.cn",
            "https://b.jia.360.cn:8888",
        ] {
            assert!(
                play_info(&serde_json::json!({"errorCode":0,"flashUrl":url}).to_string()).is_err()
            );
        }
        let error = play_info(r#"{"errorCode":3,"errorMsg":"secret"}"#)
            .err()
            .unwrap();
        assert!(!error.contains("secret"));
    }
}
