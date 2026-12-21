mod api;
mod error;

pub use api::*;
pub use error::*;
use reqwest::{Method, RequestBuilder, Url};
use serde::Serialize;
use serde_json::Value;

/// LINE Login API の既定の接続先。
const DEFAULT_BASE_URL: &str = "https://api.line.me";

pub struct LineLoginClient {
    pub(crate) context: LineContext,
}

impl LineLoginClient {
    pub fn new<T: ToString, S: ToString>(client_id: T, client_secret: S) -> Self {
        Self {
            context: LineContext {
                client_id: Some(client_id.to_string()),
                client_secret: Some(client_secret.to_string()),
                base_url: DEFAULT_BASE_URL.to_string(),
            },
        }
    }
    /// 接続先を差し替える（テスト用のモックサーバやプロキシ向け）。
    /// ホストを含まない URL や、クエリ・フラグメント付きの URL を渡すと、各 API の呼び出しが `SystemError` を返す。
    pub fn with_base_url<T: ToString>(mut self, base_url: T) -> Self {
        self.context.base_url = base_url.to_string();
        self
    }
    /// 接続先にパスをつなぐ。ホストの無い接続先はパスの先頭がホストと、クエリ・フラグメント付きの
    /// 接続先はパスがその一部と解釈されて別の宛先に送られるので、ここで止める。
    fn url(&self, path: &str) -> LineApiResponse<String> {
        match Url::parse(&self.context.base_url) {
            Ok(base) if base.has_host() && base.query().is_none() && base.fragment().is_none() => {
                Ok(format!("{}{}", base.as_str().trim_end_matches('/'), path))
            }
            _ => Err(
                LineSystemError::new(format!("invalid base url: {}", self.context.base_url)).into(),
            ),
        }
    }
    pub(crate) fn client_id(&self) -> String {
        self.context.client_id.clone().unwrap_or_default()
    }
    pub(crate) fn client_secret(&self) -> String {
        self.context.client_secret.clone().unwrap_or_default()
    }
}

pub(crate) struct LineContext {
    pub(crate) client_id: Option<String>,
    pub(crate) client_secret: Option<String>,
    pub(crate) base_url: String,
}

pub type LineApiResponse<T> = Result<T, LineLoginError>;

impl LineLoginClient {
    async fn http_response_reqwest<R>(
        response: Result<reqwest::Response, reqwest::Error>,
    ) -> LineApiResponse<R>
    where
        R: for<'de> serde::Deserialize<'de>,
    {
        let response = match response {
            Ok(v) => v,
            Err(e) => return Err(LineSystemError::new(e.to_string()).into()),
        };
        let status = response.status();
        let body = match response.bytes().await {
            Ok(v) => v.to_vec(),
            Err(e) => {
                return Err(LineHttpError::new(status.as_u16(), e.to_string()).into());
            }
        };
        let http_response_body = match String::from_utf8(body) {
            Ok(v) => v,
            Err(e) => return Err(LineSystemError::new(e.to_string()).into()),
        };
        let value = match serde_json::from_str::<Value>(&http_response_body) {
            Ok(v) => v,
            Err(e) => {
                if status == 200 && http_response_body.is_empty() {
                    return Err(LineHttpError::new(status.as_u16(), "".to_string()).into());
                }

                return Err(LineSystemError::new(e.to_string()).into());
            }
        };
        Self::http_response_text(status.as_u16(), http_response_body, value).await
    }
    async fn http_response_text<R>(
        status: u16,
        http_response_body: String,
        value: Value,
    ) -> LineApiResponse<R>
    where
        R: for<'de> serde::Deserialize<'de>,
    {
        if 400 <= status {
            return Err(match serde_json::from_value(value) {
                Ok(error) => LineApiError {
                    status,
                    error,
                    warnings: None,
                    http_response_body: Some(http_response_body),
                }
                .into(),
                Err(_) => LineHttpError::new(status, http_response_body).into(),
            });
        }

        match serde_json::from_value(value.clone()) {
            Ok(v) => Ok(v),
            Err(e) => {
                if let Ok(res) = serde_json::from_value(value.clone()) {
                    return Err(LineApiError {
                        status,
                        error: res,
                        warnings: None,
                        http_response_body: Some(http_response_body),
                    }
                    .into());
                }
                Err(LineSystemError::new(e.to_string()).into())
            }
        }
    }
    pub(crate) async fn http_get<R>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        access_token: &str,
    ) -> LineApiResponse<R>
    where
        R: for<'de> serde::Deserialize<'de>,
    {
        let build = builder2(&self.url(path)?, Method::GET, access_token);
        let request = build.query(query).body("{}");
        LineLoginClient::http_response_reqwest(request.send().await).await
    }

    pub(crate) async fn http_post<P, R>(
        &self,
        path: &str,
        value: P,
        access_token: &str,
    ) -> LineApiResponse<R>
    where
        P: Serialize + std::fmt::Debug,
        R: for<'de> serde::Deserialize<'de>,
    {
        let build = builder2(&self.url(path)?, Method::POST, access_token);

        let request = build.form(&value);
        let res = request.send().await;
        LineLoginClient::http_response_reqwest(res).await
    }
}

fn builder2(url: &str, method: Method, token: &str) -> RequestBuilder {
    let mut res = reqwest::Client::new().request(method, url);
    res = res.header("Content-Type", "application/x-www-form-urlencoded");
    if !token.is_empty() {
        res = res.header("Authorization", format!("Bearer {}", token));
    }
    res
}
