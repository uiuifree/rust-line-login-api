use line_login_api::{
    LineApiError, LineHttpError, LineLoginClient, LineLoginError, LineSystemError,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use wiremock::matchers::{
    body_string_contains, header, method, path, query_param, query_param_is_missing,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client(server: &MockServer) -> LineLoginClient {
    LineLoginClient::new("client-id", "client-secret").with_base_url(server.uri())
}

fn error_body() -> serde_json::Value {
    json!({"error": "invalid_request", "error_description": "invalid code"})
}

async fn mock_get(server: &MockServer, url_path: &str, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(url_path))
        .respond_with(response)
        .mount(server)
        .await;
}

/// Content-Length より短い本文で切断するサーバにつなぐ
async fn truncated_response_client(
    status: &'static str,
) -> (LineLoginClient, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await.unwrap();
        socket
            .write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 100\r\n\r\n{{").as_bytes())
            .await
            .unwrap();
        socket.shutdown().await.unwrap();
        // 未読のまま閉じると応答が届く前に接続が切れうるので、相手が閉じるまで読む
        let _ = socket.read_to_end(&mut Vec::new()).await;
    });
    let client = LineLoginClient::new("id", "secret").with_base_url(format!("http://{addr}"));
    (client, server)
}

#[tokio::test]
async fn create_token_posts_form_and_parses_response() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/token"))
        .and(header("content-type", "application/x-www-form-urlencoded"))
        .and(body_string_contains("grant_type=authorization_code"))
        .and(body_string_contains("code=auth-code"))
        .and(body_string_contains(
            "redirect_uri=https%3A%2F%2Fexample.com%2Fcallback",
        ))
        .and(body_string_contains("client_id=client-id"))
        .and(body_string_contains("client_secret=client-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "access",
            "expires_in": 2592000,
            "id_token": "id",
            "refresh_token": "refresh",
            "scope": "profile openid",
            "token_type": "Bearer"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server)
        .create_token("auth-code", "https://example.com/callback")
        .await
        .unwrap();
    assert_eq!(res.access_token, "access");
    assert_eq!(res.expires_in, 2592000);
    assert_eq!(res.id_token.as_deref(), Some("id"));
    assert_eq!(res.refresh_token, "refresh");
    assert_eq!(res.scope, "profile openid");
    assert_eq!(res.token_type, "Bearer");

    let requests = server.received_requests().await.unwrap();
    assert!(!requests[0].headers.contains_key("authorization"));
}

#[tokio::test]
async fn create_token_without_openid_scope_has_no_id_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "access",
            "expires_in": 2592000,
            "refresh_token": "refresh",
            "scope": "profile",
            "token_type": "Bearer"
        })))
        .mount(&server)
        .await;

    let res = client(&server).create_token("code", "uri").await.unwrap();
    assert_eq!(res.access_token, "access");
    assert_eq!(res.id_token, None);
}

#[tokio::test]
async fn base_url_trailing_slash_is_ignored() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/v2/profile",
        ResponseTemplate::new(200).set_body_json(json!({"userId": "U1", "displayName": "name"})),
    )
    .await;

    let client = LineLoginClient::new("client-id", "client-secret")
        .with_base_url(format!("{}/", server.uri()));
    let res = client.profile("token").await.unwrap();
    assert_eq!(res.user_id, "U1");
    assert_eq!(res.picture_url, None);
    assert_eq!(res.status_message, None);
}

#[tokio::test]
async fn token_verify_sends_access_token_as_query() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/oauth2/v2.1/verify"))
        .and(query_param("access_token", "access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "scope": "profile",
            "client_id": "client-id",
            "expires_in": 100
        })))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server).token_verify("access").await.unwrap();
    assert_eq!(res.scope, "profile");
    assert_eq!(res.client_id, "client-id");
    assert_eq!(res.expires_in, 100);
}

#[tokio::test]
async fn token_verify_encodes_access_token() {
    let token = "a+b/c=&client_id=x#y z%20";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/oauth2/v2.1/verify"))
        .and(query_param("access_token", token))
        .and(query_param_is_missing("client_id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "scope": "profile",
            "client_id": "client-id",
            "expires_in": 100
        })))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server).token_verify(token).await.unwrap();
    assert_eq!(res.client_id, "client-id");
}

#[tokio::test]
async fn update_access_token_posts_refresh_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/token"))
        .and(body_string_contains("grant_type=refresh_token"))
        .and(body_string_contains("refresh_token=refresh"))
        .and(body_string_contains("client_id=client-id"))
        .and(body_string_contains("client_secret=client-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "token_type": "Bearer",
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_in": 2592000,
            "scope": "profile"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server)
        .update_access_token("refresh")
        .await
        .unwrap();
    assert_eq!(res.token_type, "Bearer");
    assert_eq!(res.access_token, "new-access");
    assert_eq!(res.refresh_token, "new-refresh");
    assert_eq!(res.expires_in, 2592000);
    assert_eq!(res.scope, "profile");
}

#[tokio::test]
async fn revoke_access_token_accepts_empty_200() {
    // LINE の revoke は成功時に本文を返さない
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/revoke"))
        .and(body_string_contains("access_token=access"))
        .and(body_string_contains("client_id=client-id"))
        .and(body_string_contains("client_secret=client-secret"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    client(&server).revoke_access_token("access").await.unwrap();
}

#[tokio::test]
async fn revoke_access_token_accepts_json_200() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/revoke"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;

    client(&server).revoke_access_token("access").await.unwrap();
}

#[tokio::test]
async fn revoke_access_token_rejects_error_body_with_200() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/revoke"))
        .respond_with(ResponseTemplate::new(200).set_body_json(error_body()))
        .expect(1)
        .mount(&server)
        .await;

    let err = client(&server)
        .revoke_access_token("access")
        .await
        .unwrap_err();
    assert_eq!(err.status(), 200);
    assert_eq!(err.api_error().unwrap().error, "invalid_request");
}

#[tokio::test]
async fn error_body_without_description_is_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/revoke"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"error": "server_error"})))
        .mount(&server)
        .await;

    let err = client(&server)
        .revoke_access_token("access")
        .await
        .unwrap_err();
    let api_error = err.api_error().unwrap();
    assert_eq!(api_error.error, "server_error");
    assert_eq!(api_error.error_description, "");
}

#[tokio::test]
async fn revoke_access_token_rejects_truncated_200() {
    let (client, server) = truncated_response_client("200 OK").await;
    let err = client.revoke_access_token("access").await.unwrap_err();
    assert!(matches!(err, LineLoginError::HttpError(_)), "{err:?}");
    assert_eq!(err.status(), 200);
    server.await.unwrap();
}

#[tokio::test]
async fn revoke_access_token_returns_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/revoke"))
        .respond_with(ResponseTemplate::new(400).set_body_json(error_body()))
        .expect(1)
        .mount(&server)
        .await;

    let err = client(&server)
        .revoke_access_token("access")
        .await
        .unwrap_err();
    assert_eq!(err.status(), 400);
    let api_error = err.api_error().unwrap();
    assert_eq!(api_error.error, "invalid_request");
    assert_eq!(api_error.error_description, "invalid code");
}

#[tokio::test]
async fn revoke_access_token_error_status_with_unknown_body_is_http_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/revoke"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"message": "x"})))
        .expect(1)
        .mount(&server)
        .await;

    let err = client(&server)
        .revoke_access_token("access")
        .await
        .unwrap_err();
    assert!(matches!(err, LineLoginError::HttpError(_)), "{err:?}");
    assert_eq!(err.status(), 400);
}

#[tokio::test]
async fn id_token_verify_posts_optional_fields() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/verify"))
        .and(body_string_contains("id_token=id"))
        .and(body_string_contains("client_id=client-id"))
        .and(body_string_contains("nonce=nonce"))
        .and(body_string_contains("user_id=U1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iss": "https://access.line.me",
            "sub": "U1",
            "aud": "client-id",
            "exp": 2,
            "iat": 1,
            "auth_time": 1,
            "nonce": "nonce",
            "amr": ["pwd"],
            "name": "name",
            "picture": "https://example.com/p.png",
            "email": "user@example.com"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server)
        .id_token_verify("id", Some("nonce".to_string()), Some("U1".to_string()))
        .await
        .unwrap();
    assert_eq!(res.iss, "https://access.line.me");
    assert_eq!(res.sub, "U1");
    assert_eq!(res.aud, "client-id");
    assert_eq!(res.exp, 2);
    assert_eq!(res.iat, 1);
    assert_eq!(res.auth_time, Some(1));
    assert_eq!(res.nonce.as_deref(), Some("nonce"));
    assert_eq!(res.amr, Some(vec!["pwd".to_string()]));
    assert_eq!(res.name.as_deref(), Some("name"));
    assert_eq!(res.picture.as_deref(), Some("https://example.com/p.png"));
    assert_eq!(res.email.as_deref(), Some("user@example.com"));
}

#[tokio::test]
async fn id_token_verify_omits_missing_optional_fields() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/verify"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "iss": "https://access.line.me",
            "sub": "U1",
            "aud": "client-id",
            "exp": 2,
            "iat": 1
        })))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server)
        .id_token_verify("id", None, None)
        .await
        .unwrap();
    assert_eq!(res.nonce, None);
    assert_eq!(res.email, None);

    let requests = server.received_requests().await.unwrap();
    let body = String::from_utf8(requests[0].body.clone()).unwrap();
    assert!(!body.contains("nonce"), "{body}");
    assert!(!body.contains("user_id"), "{body}");
}

#[tokio::test]
async fn user_info_sends_bearer_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/oauth2/v2.1/userinfo"))
        .and(header("authorization", "Bearer access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "sub": "U1",
            "name": "name",
            "picture": "https://example.com/p.png"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server).user_info("access").await.unwrap();
    assert_eq!(res.sub, "U1");
    assert_eq!(res.name.as_deref(), Some("name"));
    assert_eq!(res.picture.as_deref(), Some("https://example.com/p.png"));
}

#[tokio::test]
async fn profile_sends_bearer_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/profile"))
        .and(header("authorization", "Bearer access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "userId": "U1",
            "displayName": "name",
            "pictureUrl": "https://example.com/p.png",
            "statusMessage": "hello"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server).profile("access").await.unwrap();
    assert_eq!(res.user_id, "U1");
    assert_eq!(res.display_name, "name");
    assert_eq!(
        res.picture_url.as_deref(),
        Some("https://example.com/p.png")
    );
    assert_eq!(res.status_message.as_deref(), Some("hello"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].url.query(), None);
}

#[tokio::test]
async fn friend_ship_sends_bearer_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/friendship/v1/status"))
        .and(header("authorization", "Bearer access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"friendFlag": true})))
        .expect(1)
        .mount(&server)
        .await;

    let res = client(&server).friend_ship("access").await.unwrap();
    assert!(res.friend_flag);
}

#[tokio::test]
async fn error_status_with_error_body_is_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.1/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(error_body()))
        .mount(&server)
        .await;

    let err = client(&server)
        .create_token("code", "uri")
        .await
        .unwrap_err();
    let LineLoginError::ApiError(api) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(api.status, 400);
    assert_eq!(api.error.error, "invalid_request");
    assert_eq!(api.warnings, None);
    assert_eq!(
        api.http_response_body.as_deref(),
        Some(error_body().to_string().as_str())
    );
}

#[tokio::test]
async fn expired_access_token_is_api_error() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/v2/profile",
        ResponseTemplate::new(401).set_body_json(json!({
            "error": "invalid_token",
            "error_description": "The access token expired"
        })),
    )
    .await;

    let err = client(&server).profile("access").await.unwrap_err();
    assert_eq!(err.status(), 401);
    assert_eq!(err.api_error().unwrap().error, "invalid_token");
}

#[tokio::test]
async fn success_status_with_error_body_is_api_error() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/v2/profile",
        ResponseTemplate::new(200).set_body_json(error_body()),
    )
    .await;

    let err = client(&server).profile("access").await.unwrap_err();
    assert!(matches!(err, LineLoginError::ApiError(_)), "{err:?}");
    assert_eq!(err.status(), 200);
}

#[tokio::test]
async fn error_status_with_unknown_body_is_http_error() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/v2/profile",
        ResponseTemplate::new(500).set_body_json(json!({"message": "x"})),
    )
    .await;

    let err = client(&server).profile("access").await.unwrap_err();
    let LineLoginError::HttpError(e) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(e.status, 500);
    assert_eq!(
        e.http_response_body.as_deref(),
        Some(json!({"message": "x"}).to_string().as_str())
    );
}

#[tokio::test]
async fn success_status_with_unknown_body_is_system_error() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/v2/profile",
        ResponseTemplate::new(200).set_body_json(json!({"message": "x"})),
    )
    .await;

    let err = client(&server).profile("access").await.unwrap_err();
    assert!(matches!(err, LineLoginError::SystemError(_)), "{err:?}");
    assert_eq!(err.status(), 0);
    assert!(err.api_error().is_none());
}

#[tokio::test]
async fn error_status_with_body_matching_response_is_http_error() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/friendship/v1/status",
        ResponseTemplate::new(500).set_body_json(json!({"friendFlag": false})),
    )
    .await;

    let err = client(&server).friend_ship("access").await.unwrap_err();
    assert!(matches!(err, LineLoginError::HttpError(_)), "{err:?}");
    assert_eq!(err.status(), 500);
}

#[tokio::test]
async fn invalid_json_is_system_error() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/v2/profile",
        ResponseTemplate::new(200).set_body_string("not json"),
    )
    .await;

    let err = client(&server).profile("access").await.unwrap_err();
    let LineLoginError::SystemError(e) = &err else {
        panic!("{err:?}");
    };
    assert!(e.message.is_some());
}

#[tokio::test]
async fn unreadable_body_with_error_status_is_http_error() {
    for (body, expected) in [
        (&b""[..], ""),
        (b"<html>Bad Gateway</html>", "<html>Bad Gateway</html>"),
        (b"\xff", "\u{fffd}"),
    ] {
        let server = MockServer::start().await;
        mock_get(
            &server,
            "/v2/profile",
            ResponseTemplate::new(502).set_body_bytes(body),
        )
        .await;

        let err = client(&server).profile("access").await.unwrap_err();
        let LineLoginError::HttpError(e) = &err else {
            panic!("{err:?}");
        };
        assert_eq!(e.status, 502);
        assert_eq!(e.http_response_body.as_deref(), Some(expected));
    }
}

#[tokio::test]
async fn redirect_status_is_http_error() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/friendship/v1/status",
        ResponseTemplate::new(302).set_body_json(json!({"friendFlag": true})),
    )
    .await;

    let err = client(&server).friend_ship("access").await.unwrap_err();
    assert!(matches!(err, LineLoginError::HttpError(_)), "{err:?}");
    assert_eq!(err.status(), 302);
}

#[tokio::test]
async fn redirect_is_not_followed() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/friendship/v1/status",
        ResponseTemplate::new(302).insert_header("location", "/moved"),
    )
    .await;
    Mock::given(path("/moved"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"friendFlag": true})))
        .expect(0)
        .mount(&server)
        .await;

    let err = client(&server).friend_ship("access").await.unwrap_err();
    assert_eq!(err.status(), 302);
}

#[tokio::test]
async fn empty_body_with_200_is_http_error() {
    let server = MockServer::start().await;
    mock_get(&server, "/v2/profile", ResponseTemplate::new(200)).await;

    let err = client(&server).profile("access").await.unwrap_err();
    let LineLoginError::HttpError(e) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(e.status, 200);
    assert_eq!(e.http_response_body.as_deref(), Some(""));
    assert_eq!(err.status(), 200);
    assert!(err.api_error().is_none());
}

#[tokio::test]
async fn non_utf8_body_is_system_error() {
    for body in [
        &b"\xff\xfe"[..],
        b"{\"userId\":\"U1\",\"displayName\":\"n\",\"unknown\":\"\xff\"}",
    ] {
        let server = MockServer::start().await;
        mock_get(
            &server,
            "/v2/profile",
            ResponseTemplate::new(200).set_body_bytes(body),
        )
        .await;

        let err = client(&server).profile("access").await.unwrap_err();
        assert!(matches!(err, LineLoginError::SystemError(_)), "{err:?}");
    }
}

#[tokio::test]
async fn connection_failure_is_system_error() {
    // 待ち受けを閉じたポートに向けて、接続そのものを失敗させる
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);

    let client = LineLoginClient::new("id", "secret").with_base_url(format!("http://{addr}"));
    let err = client.profile("access").await.unwrap_err();
    assert!(matches!(err, LineLoginError::SystemError(_)), "{err:?}");
    assert_eq!(err.status(), 0);
    assert!(!err.to_string().contains(&addr.to_string()), "{err}");
}

#[tokio::test]
async fn truncated_body_is_http_error() {
    let (client, server) = truncated_response_client("502 Bad Gateway").await;
    let err = client.profile("access").await.unwrap_err();
    let LineLoginError::HttpError(e) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(e.status, 502);
    assert!(e.http_response_body.is_some());
    server.await.unwrap();
}

#[tokio::test]
async fn base_url_path_prefix_is_kept() {
    let server = MockServer::start().await;
    mock_get(
        &server,
        "/proxy/line/v2/profile",
        ResponseTemplate::new(200).set_body_json(json!({"userId": "U1", "displayName": "name"})),
    )
    .await;

    let client = LineLoginClient::new("client-id", "client-secret")
        .with_base_url(format!("{}/proxy/line/", server.uri()));
    assert_eq!(client.profile("token").await.unwrap().user_id, "U1");
}

#[tokio::test]
async fn invalid_base_url_is_system_error() {
    // ホストの無い接続先はパスの先頭（oauth2 など）をホストと、クエリ・フラグメント付きの接続先は
    // パスをその一部と読まれて、別の宛先に送られうる
    for base_url in [
        "http://",
        "http:",
        "not a url",
        "mailto:user@example.com",
        "https://example.com/proxy?x=1",
        "https://example.com/#frag",
    ] {
        let client = LineLoginClient::new("id", "secret").with_base_url(base_url);
        let err = client.create_token("code", "uri").await.unwrap_err();
        let LineLoginError::SystemError(e) = &err else {
            panic!("{base_url}: {err:?}");
        };
        assert_eq!(
            e.message.as_deref(),
            Some(format!("invalid base url: {base_url}").as_str())
        );
        let err = client.profile("token").await.unwrap_err();
        assert!(matches!(err, LineLoginError::SystemError(_)), "{err:?}");
    }
}

#[test]
fn errors_convert_to_boxed_error_with_message() {
    fn boxed(err: impl Into<LineLoginError>) -> Box<dyn std::error::Error + Send + Sync> {
        fn fail(err: LineLoginError) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            Err(err)?
        }
        fail(err.into()).unwrap_err()
    }

    let api = LineApiError {
        status: 400,
        error: serde_json::from_value(error_body()).unwrap(),
        warnings: None,
        http_response_body: None,
    };
    assert_eq!(
        boxed(api).to_string(),
        "LINE API error (status 400): invalid_request: invalid code"
    );
    assert_eq!(
        boxed(LineHttpError::new(502, "body".to_string())).to_string(),
        "unexpected HTTP response (status 502)"
    );
    assert_eq!(
        boxed(LineSystemError::new("timeout".to_string())).to_string(),
        "timeout"
    );
}
