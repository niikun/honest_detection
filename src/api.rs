//! 台帳と評判を HTTP で読む・書くための API（Axum）。
//!
//! - `GET  /reputation/{id}`  エージェント1人の評判
//! - `GET  /reputations`      全員分の評判
//! - `GET  /head`            台帳の件数と最後のハッシュ（外の人が控える値）
//! - `GET  /verify?hash=..`   控えのハッシュと台帳を照らし合わせる
//! - `POST /events`           台帳にイベントを1件足す
//!
//! 共有状態は `Arc<RwLock<LedgerState>>`。読む口は `read()`、書く口は `write()`。
//! ハンドラの中に `.await` は無く、ロックは関数の終わりで手放される。
use std::sync::{Arc, RwLock};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::ledger::{Event, EventType, Ledger, Reputation};
use crate::Params;

/// 台帳と、その台帳を作った実験の設定（人数 `n` とラウンド数 `epochs` を評判の計算に使う）。
pub struct LedgerState {
    pub ledger: Ledger,
    pub params: Params,
}

pub type SharedState = Arc<RwLock<LedgerState>>;

impl LedgerState {
    pub fn new(ledger: Ledger, params: Params) -> SharedState {
        Arc::new(RwLock::new(LedgerState { ledger, params }))
    }
}

type ApiError = (StatusCode, String);

fn lock_error() -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, "lock is poisoned".to_string())
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (StatusCode::BAD_REQUEST, message.into())
}

pub fn router(state: SharedState) -> Router {
    Router::new()
        .route("/reputation/{id}", get(get_reputation))
        .route("/reputations", get(get_reputations))
        .route("/head", get(get_head))
        .route("/verify", get(get_verify))
        .route("/events", post(post_event))
        .with_state(state)
}

// ---------- 応答の形 ----------

/// 評判は1つの数字にまとめず、数えたものをそのまま返す（重みは受け取る側が決める）。
#[derive(Debug, Serialize)]
pub struct ReputationView {
    pub agent: usize,
    /// 通報されて本物と判定された回数（同じラウンドは1回）
    pub guilty_count: usize,
    /// 偽の通報をした回数
    pub false_report_count: usize,
    /// 通報された回数（同じラウンド・同じ人は1回）
    pub observed_count: usize,
}

#[derive(Debug, Serialize)]
pub struct HeadView {
    pub length: usize,
    /// 最後のハッシュ（16進）。台帳が空なら null
    pub head: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct VerifyView {
    /// 先頭から作り直した最後のハッシュが、渡された控えと一致したか
    pub matches_head: bool,
    /// 保存されたハッシュと作り直したハッシュが最初に食い違った件数（なければ null）
    pub first_mismatch: Option<usize>,
    /// 書き換えなし（食い違いなし かつ 控えと一致）
    pub valid: bool,
    pub length: usize,
}

#[derive(Debug, Deserialize)]
pub struct VerifyQuery {
    pub hash: String,
}

fn head_view(ledger: &Ledger) -> HeadView {
    HeadView {
        length: ledger.read().len(),
        head: ledger.head().map(to_hex),
    }
}

fn reputation_views(state: &LedgerState) -> Vec<ReputationView> {
    let mut reputation = Reputation::new(&state.params);
    reputation.verify(&state.ledger, &state.params);
    (0..state.params.n)
        .map(|i| ReputationView {
            agent: i,
            guilty_count: reputation.guilty_counts[i],
            false_report_count: reputation.false_report_counts[i],
            observed_count: reputation.observed_counts[i],
        })
        .collect()
}

// ---------- ハンドラ ----------

async fn get_reputation(
    State(state): State<SharedState>,
    Path(id): Path<usize>,
) -> Result<Json<ReputationView>, ApiError> {
    let state = state.read().map_err(|_| lock_error())?;
    if id >= state.params.n {
        return Err((StatusCode::NOT_FOUND, format!("agent {id} not found (n = {})", state.params.n)));
    }
    let mut views = reputation_views(&state);
    Ok(Json(views.swap_remove(id)))
}

async fn get_reputations(
    State(state): State<SharedState>,
) -> Result<Json<Vec<ReputationView>>, ApiError> {
    let state = state.read().map_err(|_| lock_error())?;
    Ok(Json(reputation_views(&state)))
}

async fn get_head(State(state): State<SharedState>) -> Result<Json<HeadView>, ApiError> {
    let state = state.read().map_err(|_| lock_error())?;
    Ok(Json(head_view(&state.ledger)))
}

async fn get_verify(
    State(state): State<SharedState>,
    Query(query): Query<VerifyQuery>,
) -> Result<Json<VerifyView>, ApiError> {
    let record = from_hex(&query.hash)
        .ok_or_else(|| bad_request("hash must be a hex string (e.g. 64 hex digits for SHA-256)"))?;
    let state = state.read().map_err(|_| lock_error())?;
    let (first_mismatch, matches_head) = state.ledger.verify_chain(&record);
    Ok(Json(VerifyView {
        matches_head,
        first_mismatch,
        valid: matches_head && first_mismatch.is_none(),
        length: state.ledger.read().len(),
    }))
}

/// 台帳にイベントを1件足す。人数・ラウンド数の範囲外は 400（評判の計算で添字が外れるため）。
/// 認証は無い（学習用）。
async fn post_event(
    State(state): State<SharedState>,
    Json(event): Json<Event>,
) -> Result<(StatusCode, Json<HeadView>), ApiError> {
    let mut state = state.write().map_err(|_| lock_error())?;
    validate_event(&event, &state.params)?;
    state.ledger.append(event);
    Ok((StatusCode::CREATED, Json(head_view(&state.ledger))))
}

fn validate_event(event: &Event, params: &Params) -> Result<(), ApiError> {
    if event.round >= params.epochs {
        return Err(bad_request(format!("round must be < {}", params.epochs)));
    }
    let in_range = |id: usize| id < params.n;
    let ok = match event.kind {
        EventType::Report { observer, observed } | EventType::Judge { observer, observed, .. } => {
            in_range(observer) && in_range(observed)
        }
        EventType::Reward { who, reward } => in_range(who) && reward.is_finite(),
    };
    if ok {
        Ok(())
    } else {
        Err(bad_request(format!("agent ids must be < {} (and reward finite)", params.n)))
    }
}

// ---------- 16進 ----------

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || s.len() % 2 != 0 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    /// n = 4, epochs = 3 の小さな台帳。
    /// ラウンド0: 0→2、1→2 が本物（2 は1回と数える）／ラウンド1: 3→0 が偽の通報
    fn test_state() -> SharedState {
        let mut params = Params::default();
        params.n = 4;
        params.epochs = 3;
        let mut ledger = Ledger::new();
        ledger.append(Event::new(0, EventType::Judge { observer: 0, observed: 2, is_guilty: true }));
        ledger.append(Event::new(0, EventType::Judge { observer: 1, observed: 2, is_guilty: true }));
        ledger.append(Event::new(1, EventType::Judge { observer: 3, observed: 0, is_guilty: false }));
        LedgerState::new(ledger, params)
    }

    async fn call(app: &Router, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, serde_json::Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        let request = match body {
            Some(json) => {
                builder = builder.header("content-type", "application/json");
                builder.body(Body::from(json.to_string())).unwrap()
            }
            None => builder.body(Body::empty()).unwrap(),
        };
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| serde_json::Value::String(String::from_utf8_lossy(&bytes).to_string()));
        (status, value)
    }

    fn head_of(state: &SharedState) -> String {
        to_hex(state.read().unwrap().ledger.head().unwrap())
    }

    #[test]
    fn test_hex_roundtrip() {
        let bytes = vec![0u8, 1, 15, 16, 255];
        assert_eq!(to_hex(&bytes), "00010f10ff");
        assert_eq!(from_hex("00010f10ff"), Some(bytes));
        assert_eq!(from_hex(""), None);
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex("+f"), None);
    }

    #[tokio::test]
    async fn test_get_reputation() {
        let app = router(test_state());
        let (status, body) = call(&app, "GET", "/reputation/2", None).await;
        assert_eq!(status, StatusCode::OK);
        // 同じラウンドに2人が通報しても犯罪歴は1回
        assert_eq!(body["agent"], 2);
        assert_eq!(body["guilty_count"], 1);
        assert_eq!(body["false_report_count"], 0);
        assert_eq!(body["observed_count"], 1);

        let (_, body) = call(&app, "GET", "/reputation/3", None).await;
        assert_eq!(body["false_report_count"], 1);
        assert_eq!(body["guilty_count"], 0);
    }

    #[tokio::test]
    async fn test_get_reputation_out_of_range() {
        let app = router(test_state());
        let (status, _) = call(&app, "GET", "/reputation/4", None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn test_get_reputations() {
        let app = router(test_state());
        let (status, body) = call(&app, "GET", "/reputations", None).await;
        assert_eq!(status, StatusCode::OK);
        let list = body.as_array().unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[2]["guilty_count"], 1);
        assert_eq!(list[3]["false_report_count"], 1);
        assert_eq!(list[1]["guilty_count"], 0);
    }

    #[tokio::test]
    async fn test_head() {
        let state = test_state();
        let app = router(state.clone());
        let (status, body) = call(&app, "GET", "/head", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["length"], 3);
        assert_eq!(body["head"], head_of(&state));
        assert_eq!(body["head"].as_str().unwrap().len(), 64);

        // 空の台帳
        let empty = LedgerState::new(Ledger::new(), Params::default());
        let (_, body) = call(&router(empty), "GET", "/head", None).await;
        assert_eq!(body["length"], 0);
        assert!(body["head"].is_null());
    }

    #[tokio::test]
    async fn test_verify() {
        let state = test_state();
        let app = router(state.clone());

        let (status, body) = call(&app, "GET", &format!("/verify?hash={}", head_of(&state)), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["valid"], true);
        assert_eq!(body["matches_head"], true);
        assert!(body["first_mismatch"].is_null());

        // 控えと違うハッシュ
        let wrong = "0".repeat(64);
        let (_, body) = call(&app, "GET", &format!("/verify?hash={wrong}"), None).await;
        assert_eq!(body["valid"], false);
        assert_eq!(body["matches_head"], false);

        // 16進でない
        let (status, _) = call(&app, "GET", "/verify?hash=zz", None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_post_event_appends_and_moves_head() {
        let state = test_state();
        let app = router(state.clone());
        let before = head_of(&state);

        let event = r#"{"round":2,"kind":{"Report":{"observer":0,"observed":1}}}"#;
        let (status, body) = call(&app, "POST", "/events", Some(event)).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(body["length"], 4);
        assert_ne!(body["head"], before);
        assert_eq!(body["head"], head_of(&state));

        // 足したあとも、新しい控えで検証すると書き換えなし
        let (_, body) = call(&app, "GET", &format!("/verify?hash={}", head_of(&state)), None).await;
        assert_eq!(body["valid"], true);
    }

    #[tokio::test]
    async fn test_post_event_rejects_out_of_range() {
        let state = test_state();
        let app = router(state.clone());
        let before = head_of(&state);

        // round は epochs(3) 未満
        let bad_round = r#"{"round":3,"kind":{"Report":{"observer":0,"observed":1}}}"#;
        let (status, _) = call(&app, "POST", "/events", Some(bad_round)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // エージェント番号は n(4) 未満
        let bad_agent = r#"{"round":0,"kind":{"Judge":{"observer":0,"observed":9,"is_guilty":true}}}"#;
        let (status, _) = call(&app, "POST", "/events", Some(bad_agent)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // 台帳は変わっていない
        assert_eq!(head_of(&state), before);
        assert_eq!(state.read().unwrap().ledger.read().len(), 3);
    }
}
