# Changelog

このプロジェクトの注目すべき変更はこのファイルに記録する。
形式は [Keep a Changelog](https://keepachangelog.com/ja/1.1.0/) に、
バージョニングは [Semantic Versioning](https://semver.org/lang/ja/) に準拠する。

## [0.2.0] - 2026-12-24

0.1.3 からの変更をまとめた。

### 変更

- **互換性の変更:** `LineLoginCreateTokenResponse::id_token` を `Option<String>` にした。スコープに `openid` を
  含めたときだけ `Some` になる。使う側は `if let Some(id_token) = res.id_token` のように取り出す
- **互換性の変更:** 2xx 以外の応答は必ずエラーで返す。LINE のエラーの形なら `LineLoginError::ApiError`、
  それ以外は `LineLoginError::HttpError` になる（これまでは本文が JSON でないと `SystemError` だった）
- **互換性の変更:** リダイレクトを追わない。3xx の応答は `HttpError` になる
- `reqwest` を 0.11 から 0.13 に上げた。TLS の実装は、`reqwest` の既定に合わせて OS のもの（native-tls）から
  rustls に変わる

### 追加

- `LineLoginClient::with_base_url`: 接続先を差し替える（テスト用のモックサーバやプロキシ向け）
- `LineLoginError`・`LineApiError`・`LineHttpError`・`LineSystemError` に `Display` と `std::error::Error` を実装した。
  `?` で `Box<dyn std::error::Error>` などに変換できる

### 修正

- `openid` を含めないログインで、`create_token` が応答の読み取りに失敗していた
- `revoke_access_token` が、エラーの応答を成功として返すことがあった
- `token_verify` が、アクセストークンを URL エンコードせずに送っていた
- `error_description` の無いエラーの応答も `ApiError` として返す
