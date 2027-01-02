//! Optional 360 IoT client. Only the app's own authorized configuration and
//! the current official login session may be used here.
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, RequestBuilder, header};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::LazyLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;
use uuid::Uuid;

const LOGIN: &str = "360 登录已过期，请重新登录。";
const NETWORK: &str = "无法连接 360 IoT 服务，请检查网络。";
const INVALID: &str = "360 IoT 服务返回异常。";
const DENIED: &str = "360 IoT 服务拒绝了请求，请检查应用授权和设备权限。";

pub(super) struct App {
    key: String,
    secret: String,
    client_id: String,
    session: Mutex<Option<Session>>,
}

// The gateway issues one short-lived sid per login. Serializing IoT calls
// avoids concurrent exchanges invalidating one another. Never store Q/T.
struct Session {
    account: [u8; 32],
    sid: String,
    started: Instant,
}

static CLIENT: LazyLock<Option<Client>> = LazyLock::new(|| {
    Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .user_agent(concat!("AutoBackup/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .build()
        .ok()
});

fn login_fields(cookie: &str) -> Result<Value, &'static str> {
    let mut fields = json!({});
    for (name, value) in cookie
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
    {
        if !matches!(name, "Q" | "T") {
            continue;
        }
        if value.is_empty() || value.chars().any(char::is_control) || !fields[name].is_null() {
            return Err(LOGIN);
        }
        fields[name] = Value::String(value.to_owned());
    }
    if fields["Q"].is_null() || fields["T"].is_null() {
        return Err(LOGIN);
    }
    Ok(fields)
}

#[derive(Clone, Copy)]
enum Call<'a> {
    Login,
    Products,
    Step {
        sn: &'a str,
        product: &'a str,
        direction: u8,
    },
}

impl App {
    pub(super) fn new(key: String, secret: String) -> Result<Self, String> {
        let key = key.trim();
        let secret = secret.trim();
        if [key, secret].iter().any(|value| {
            value.is_empty() || value.len() > 512 || !value.bytes().all(|b| b.is_ascii_graphic())
        }) {
            return Err("请输入有效的 360 IoT 应用标识和密钥。".into());
        }
        Ok(Self {
            key: key.to_owned(),
            secret: secret.to_owned(),
            client_id: Uuid::new_v4().simple().to_string(),
            session: Mutex::new(None),
        })
    }

    fn request(
        &self,
        call: Call<'_>,
        login: &Value,
        sid: Option<&str>,
    ) -> Result<RequestBuilder, &'static str> {
        let client = CLIENT.as_ref().ok_or(NETWORK)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "请检查系统时间。")?;
        let ts = now.as_secs().to_string();
        let nonce = (1 + Uuid::new_v4().as_u128() % 99_999_999_999).to_string();
        let mut digest = md5::Context::new();
        for field in [&self.key, &self.client_id, &ts, &nonce, &self.secret] {
            digest.consume(field);
        }
        let signature = format!("{:x}", digest.finalize());
        let mut auth = login.clone();
        if let Some(sid) = sid {
            auth["sid"] = Value::String(sid.to_owned());
        }
        let mut authorization =
            header::HeaderValue::from_str(&format!("jws {}", STANDARD.encode(auth.to_string())))
                .map_err(|_| LOGIN)?;
        authorization.set_sensitive(true);

        let request = match call {
            Call::Login => client
                .post("https://app.home.360.cn/v1/app/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(""),
            Call::Products => client.get("https://app.home.360.cn/v1/iot/device/list?bind_type=0"),
            Call::Step {
                sn,
                product,
                direction,
            } => {
                // One bounded movement per press. The action SID is unrelated
                // to the login sid and is never reused for a different step.
                let input = json!({
                    "SID": &Uuid::new_v4().simple().to_string()[..16],
                    "Action": "1",
                    "Direction": direction.to_string(),
                    "MsgID": now.as_millis().to_string(),
                })
                .to_string();
                client
                    .post("https://app.home.360.cn/v1/iot/device/invoke_service_async")
                    .form(&[
                        ("product_key", product),
                        ("device_name", sn),
                        ("identifier", "PTZActionControlV2"),
                        ("input", &input),
                        ("timeout", "7"),
                    ])
            }
        };
        Ok(request
            .header(header::AUTHORIZATION, authorization)
            .header(header::ACCEPT, "application/json")
            .query(&[
                ("appkey", self.key.as_str()),
                ("sign_ts", &ts),
                ("sign_no", &nonce),
                ("appver", env!("CARGO_PKG_VERSION")),
                ("m2", &self.client_id),
                ("sign", &signature),
                ("ci_brand", "AutoBackup"),
                ("ci_model", std::env::consts::ARCH),
                ("ci_osver", std::env::consts::OS),
                ("ci_lang", "zh-CN"),
            ]))
    }

    async fn send(
        &self,
        call: Call<'_>,
        login: &Value,
        sid: Option<&str>,
    ) -> Result<Value, &'static str> {
        let mut response = self
            .request(call, login, sid)?
            .send()
            .await
            .map_err(|_| NETWORK)?;
        if !response.status().is_success() {
            return Err(if response.status().is_client_error() {
                DENIED
            } else {
                NETWORK
            });
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
            if body.len() + chunk.len() > 2 * 1024 * 1024 {
                return Err(INVALID);
            }
            body.extend_from_slice(&chunk);
        }
        data(serde_json::from_slice(&body).map_err(|_| INVALID)?)
    }

    async fn run(&self, cookie: &str, call: Call<'_>) -> Result<Value, &'static str> {
        let login = login_fields(cookie)?;
        let account: [u8; 32] = Sha256::digest(login.to_string()).into();
        let mut session = self.session.lock().await;
        if session.as_ref().is_some_and(|s| {
            s.account != account || s.started.elapsed() >= Duration::from_secs(600)
        }) {
            *session = None;
        }
        for _ in 0..2 {
            if session.is_none() {
                let data = self.send(Call::Login, &login, None).await?;
                let sid = ["sid", "home_sid"]
                    .into_iter()
                    .filter_map(|key| data[key].as_str())
                    .find(|value| !value.is_empty())
                    .ok_or(LOGIN)?;
                *session = Some(Session {
                    account,
                    sid: sid.to_owned(),
                    started: Instant::now(),
                });
            }
            // Only replay an explicitly rejected login. A transport timeout might
            // mean a physical movement already happened.
            let result = self
                .send(call, &login, session.as_ref().map(|s| s.sid.as_str()))
                .await;
            if result != Err(LOGIN) {
                return result;
            }
            *session = None;
        }
        Err(LOGIN)
    }

    pub(super) async fn products(&self, cookie: &str) -> Result<HashMap<String, String>, String> {
        product_map(&self.run(cookie, Call::Products).await?).map_err(String::from)
    }

    pub(super) async fn step(
        &self,
        cookie: &str,
        sn: &str,
        product: &str,
        direction: u8,
    ) -> Result<(), String> {
        if direction > 7 || sn.trim().is_empty() || product.trim().is_empty() {
            return Err("360 云台设备或方向无效。".into());
        }
        self.run(
            cookie,
            Call::Step {
                sn,
                product,
                direction,
            },
        )
        .await?;
        Ok(())
    }
}

fn code(value: &Value) -> Result<i64, &'static str> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse().ok())
        .ok_or(INVALID)
}

fn data(mut reply: Value) -> Result<Value, &'static str> {
    let outer = code(&reply["code"])?;
    let inner = match reply["data"].get("errno") {
        Some(errno) => code(errno)?,
        None => 0,
    };
    match if inner == 0 { outer } else { inner } {
        0 if reply["data"].is_object() => Ok(reply["data"].take()),
        0 => Err(INVALID),
        100003 | 102003 | 102004 | 101997..=102001 => Err(LOGIN),
        _ => Err(DENIED),
    }
}

fn product_map(data: &Value) -> Result<HashMap<String, String>, &'static str> {
    let devices = data["devices"].as_array().ok_or(INVALID)?;
    Ok(devices
        .iter()
        .filter_map(|device| {
            let sn = device["device_name"].as_str()?.trim();
            let key = device["product_key"].as_str()?.trim();
            (!sn.is_empty() && !key.is_empty()).then(|| (sn.to_owned(), key.to_owned()))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> App {
        App::new("test_app".into(), "test_parameter".into()).unwrap()
    }

    #[test]
    fn caller_supplies_a_complete_application_for_each_login() {
        for (key, secret) in [
            ("", "abc"),
            ("abc", "  "),
            ("a b", "test"),
            ("abc", "foo\nbar"),
        ] {
            assert!(App::new(key.to_owned(), secret.to_owned()).is_err());
        }
        let first = fixture();
        let second = fixture();
        assert_ne!(first.client_id, second.client_id);
        assert!(first.session.try_lock().unwrap().is_none());
    }

    #[test]
    fn exchange_uses_only_the_current_session_and_fixed_host() {
        let app = fixture();
        for invalid in ["", "Q=a", "Q=a; T=", "Q=a; T=b; T=c", "Q=a\nb; T=c"] {
            assert_eq!(login_fields(invalid), Err(LOGIN));
        }
        let login = login_fields("other=x; Q=one==; T=two").unwrap();
        assert_eq!(login, json!({"Q":"one==", "T":"two"}));
        for (call, sid, path) in [
            (Call::Login, None, "/v1/app/login"),
            (Call::Products, Some("test-session"), "/v1/iot/device/list"),
        ] {
            let request = app.request(call, &login, sid).unwrap().build().unwrap();
            assert_eq!(request.url().scheme(), "https");
            assert_eq!(request.url().host_str(), Some("app.home.360.cn"));
            assert_eq!(request.url().path(), path);
            let auth = &request.headers()[header::AUTHORIZATION];
            assert!(auth.is_sensitive());
            let encoded = auth.to_str().unwrap().strip_prefix("jws ").unwrap();
            let decoded: Value =
                serde_json::from_slice(&STANDARD.decode(encoded).unwrap()).unwrap();
            assert_eq!(decoded["Q"], "one==");
            assert_eq!(decoded["T"], "two");
            assert_eq!(decoded["sid"].as_str(), sid);
            assert!(!request.url().as_str().contains(&app.secret));
            let query: HashMap<_, _> = request.url().query_pairs().collect();
            assert_eq!(query["ci_brand"], "AutoBackup");
            assert_eq!(query["appkey"], app.key.as_str());
            if sid.is_some() {
                assert_eq!(query["bind_type"], "0");
            }
        }
    }

    #[tokio::test]
    async fn ptz_uses_single_steps_with_distinct_movement_ids() {
        let app = fixture();
        assert_eq!(
            app.step("", "sn", "product", 8).await.unwrap_err(),
            "360 云台设备或方向无效。"
        );
        let login = login_fields("Q=q; T=t").unwrap();
        let mut ids = std::collections::HashSet::new();
        for direction in 0..=7 {
            let call = Call::Step {
                sn: "test+sn",
                product: "a&b",
                direction,
            };
            let request = app
                .request(call, &login, Some("test-session"))
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(request.method(), reqwest::Method::POST);
            assert_eq!(request.url().path(), "/v1/iot/device/invoke_service_async");
            let form: HashMap<_, _> =
                url::form_urlencoded::parse(request.body().unwrap().as_bytes().unwrap()).collect();
            assert_eq!(form["device_name"], "test+sn");
            assert_eq!(form["product_key"], "a&b");
            assert_eq!(form["identifier"], "PTZActionControlV2");
            let input: Value = serde_json::from_str(&form["input"]).unwrap();
            assert_eq!(input["Action"], "1");
            assert_eq!(input["Direction"], direction.to_string());
            let id = input["SID"].as_str().unwrap();
            assert_eq!(id.len(), 16);
            assert!(ids.insert(id.to_owned()));
            assert!(input["MsgID"].as_str().unwrap().parse::<u64>().is_ok());
        }
    }

    #[test]
    fn only_complete_authorized_devices_and_explicit_success_are_accepted() {
        let reply = json!({"code": "0", "data":{"devices":[
            {"device_name":"test-camera", "product_key":"test-product"},
            {"device_name":"missing"}, {"product_key":"missing"}, null
        ]}});
        assert_eq!(
            product_map(&data(reply).unwrap()).unwrap(),
            HashMap::from([("test-camera".into(), "test-product".into())])
        );
        assert_eq!(data(json!({"code":102003})), Err(LOGIN));
        assert_eq!(
            data(json!({"code":0,"data":{"errno":"99","errmsg":"private"}})),
            Err(DENIED)
        );
        assert_eq!(data(json!({"data":{}})), Err(INVALID));
        assert_eq!(data(json!({"code":0})), Err(INVALID));
    }
}
