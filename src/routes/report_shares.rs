//! Explicit, owner-published snapshots. Public reads never aggregate scrobbles.
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::get,
    Json, Router,
};
use rand::RngCore;
use serde_json::{json, Value};
use sqlx::PgPool;

use super::report::{DateRange, Report};
use crate::auth::AuthUser;

type Error = (StatusCode, Json<Value>);
fn error(status: StatusCode, message: &str) -> Error {
    (status, Json(json!({"error": message})))
}
fn database_error(e: sqlx::Error) -> Error {
    tracing::error!(error = %e, "Rewind snapshot storage failed");
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Unable to access Rewind snapshot",
    )
}
async fn owner(pool: &PgPool, headers: &HeaderMap) -> Result<i64, Error> {
    AuthUser::from_headers(pool, headers)
        .await
        .map(|user| user.id)
        .map_err(|status| error(status, "Unable to authenticate request"))
}
fn validate(year: i32, report: &Report) -> Result<(), Error> {
    let invalid = || {
        error(
            StatusCode::BAD_REQUEST,
            "Snapshot must be a UTC Rewind for this year",
        )
    };
    if !(1..=9999).contains(&year)
        || report.schema_version != 1
        || report.timezone != "UTC"
        || report.start != format!("{year:04}-01-01")
        || !report.end.starts_with(&format!("{year:04}-"))
    {
        return Err(invalid());
    }
    DateRange::parse(&report.start, &report.end).map_err(|_| invalid())?;
    Ok(())
}

pub fn router() -> Router<PgPool> {
    Router::new()
        .route("/year/{year}", get(status).put(publish).delete(revoke))
        .route("/public/{token}", get(public_snapshot))
        .layer(middleware::from_fn(no_cache))
}
async fn no_cache(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response.headers_mut().insert(
        "x-robots-tag",
        "noindex, nofollow, noarchive".parse().unwrap(),
    );
    response
        .headers_mut()
        .insert("referrer-policy", "no-referrer".parse().unwrap());
    response
}
async fn status(
    headers: HeaderMap,
    State(pool): State<PgPool>,
    Path(year): Path<i32>,
) -> Result<Json<Value>, Error> {
    let user_id = owner(&pool, &headers).await?;
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT token, updated_at FROM rewind_shares WHERE user_id=$1 AND year=$2")
            .bind(user_id)
            .bind(year)
            .fetch_optional(&pool)
            .await
            .map_err(database_error)?;
    Ok(Json(match row {
        Some((token, updated_at)) => {
            json!({"enabled": true, "token": token, "updated_at": updated_at})
        }
        None => json!({"enabled": false}),
    }))
}
async fn publish(
    headers: HeaderMap,
    State(pool): State<PgPool>,
    Path(year): Path<i32>,
    Json(report): Json<Report>,
) -> Result<Json<Value>, Error> {
    let user_id = owner(&pool, &headers).await?;
    validate(year, &report)?;
    // Accept only the typed, rendered report, not arbitrary account data. This is
    // user-published content, not an attestation of listening history. Unknown
    // JSON fields are discarded when serializing it back to storage.
    let mut bytes = [0_u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let now = chrono::Utc::now().timestamp();
    let token: String = sqlx::query_scalar(
        "INSERT INTO rewind_shares (user_id,year,token,snapshot,updated_at) VALUES ($1,$2,$3,$4,$5)
         ON CONFLICT (user_id,year) DO UPDATE SET snapshot=EXCLUDED.snapshot, updated_at=EXCLUDED.updated_at
         RETURNING token")
        .bind(user_id).bind(year).bind(hex::encode(bytes)).bind(sqlx::types::Json(report)).bind(now)
        .fetch_one(&pool).await.map_err(database_error)?;
    Ok(Json(
        json!({"enabled": true, "token": token, "updated_at": now}),
    ))
}
async fn revoke(
    headers: HeaderMap,
    State(pool): State<PgPool>,
    Path(year): Path<i32>,
) -> Result<Json<Value>, Error> {
    let user_id = owner(&pool, &headers).await?;
    sqlx::query("DELETE FROM rewind_shares WHERE user_id=$1 AND year=$2")
        .bind(user_id)
        .bind(year)
        .execute(&pool)
        .await
        .map_err(database_error)?;
    Ok(Json(json!({"enabled": false})))
}
async fn public_snapshot(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
) -> Result<Json<Value>, Error> {
    let missing = || error(StatusCode::NOT_FOUND, "This Rewind link is unavailable");
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(missing());
    }
    let snapshot: Option<sqlx::types::Json<Value>> =
        sqlx::query_scalar("SELECT snapshot FROM rewind_shares WHERE token=$1")
            .bind(token)
            .fetch_optional(&pool)
            .await
            .map_err(database_error)?;
    snapshot.map(|value| Json(value.0)).ok_or_else(missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn report(plays: i64) -> Report {
        serde_json::from_value(json!({
            "schema_version":1,"start":"2026-01-01","end":"2026-12-08","timezone":"UTC","generated_at":1,
            "totals":{"plays":plays,"artists":0,"tracks":0,"albums":0,"recorded_seconds":0,"plays_with_duration":0,"active_days":0},
            "monthly_eras":[],"artist_days":[],"top_artists":[],"top_tracks":[],"top_albums":[],"activity":[],
            "secret":"must not survive typed serialization"
        })).unwrap()
    }
    fn headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        headers
    }
    #[test]
    fn snapshot_schema_and_year_are_checked() {
        let mut snapshot = report(1);
        assert!(validate(2026, &snapshot).is_ok());
        assert!(validate(2025, &snapshot).is_err());
        assert!(serde_json::to_value(&snapshot)
            .unwrap()
            .get("secret")
            .is_none());
        snapshot.end = "2026-02-30".into();
        assert!(validate(2026, &snapshot).is_err());
        snapshot.end = "2026-12-08".into();
        snapshot.timezone = "local".into();
        assert!(validate(2026, &snapshot).is_err());
    }

    #[tokio::test]
    #[ignore = "requires SCROB_TEST_DATABASE_URL; uses isolated temporary tables"]
    async fn snapshot_lifecycle_is_private_revocable_and_does_not_aggregate() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&std::env::var("SCROB_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TEMP TABLE users (id bigint PRIMARY KEY,username text,password_hash text,is_admin boolean,is_private boolean,created_at bigint);
            CREATE TEMP TABLE api_tokens (user_id bigint,token text,revoked boolean,last_used_at bigint);
            INSERT INTO users VALUES (1,'owner','unused',false,true,0),(2,'other','unused',false,false,0);
            INSERT INTO api_tokens VALUES (1,'owner',false,0),(2,'other',false,0);")
            .execute(&pool).await.unwrap();
        sqlx::raw_sql(
            &include_str!("../../migrations/004_rewind_shares.sql")
                .replace("CREATE TABLE", "CREATE TEMP TABLE"),
        )
        .execute(&pool)
        .await
        .unwrap();
        // A broken scrobs table proves public reads/status/publishing never query
        // listening history. Only the explicit private report refresh does that.
        sqlx::query("CREATE TEMP TABLE scrobs (unusable boolean)")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            status(HeaderMap::new(), State(pool.clone()), Path(2026))
                .await
                .unwrap_err()
                .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            publish(
                HeaderMap::new(),
                State(pool.clone()),
                Path(2026),
                Json(report(1))
            )
            .await
            .unwrap_err()
            .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            revoke(HeaderMap::new(), State(pool.clone()), Path(2026))
                .await
                .unwrap_err()
                .0,
            StatusCode::UNAUTHORIZED
        );
        let initial = status(headers("owner"), State(pool.clone()), Path(2026))
            .await
            .unwrap()
            .0;
        assert_eq!(initial["enabled"], false);
        let enabled = publish(
            headers("owner"),
            State(pool.clone()),
            Path(2026),
            Json(report(1)),
        )
        .await
        .unwrap()
        .0;
        let token = enabled["token"].as_str().unwrap().to_owned();
        assert_eq!(token.len(), 64);
        assert_eq!(
            status(headers("other"), State(pool.clone()), Path(2026))
                .await
                .unwrap()
                .0["enabled"],
            false
        );
        let _ = revoke(headers("other"), State(pool.clone()), Path(2026))
            .await
            .unwrap();
        let read = public_snapshot(State(pool.clone()), Path(token.clone()))
            .await
            .unwrap()
            .0;
        assert_eq!(read["totals"]["plays"], 1);
        assert!(read.get("secret").is_none());
        assert!(read.get("username").is_none());
        assert_eq!(
            publish(
                headers("owner"),
                State(pool.clone()),
                Path(2025),
                Json(report(1))
            )
            .await
            .unwrap_err()
            .0,
            StatusCode::BAD_REQUEST
        );
        let refreshed = publish(
            headers("owner"),
            State(pool.clone()),
            Path(2026),
            Json(report(2)),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(refreshed["token"], token);
        assert_eq!(
            public_snapshot(State(pool.clone()), Path(token.clone()))
                .await
                .unwrap()
                .0["totals"]["plays"],
            2
        );
        let _ = revoke(headers("owner"), State(pool.clone()), Path(2026))
            .await
            .unwrap();
        assert_eq!(
            public_snapshot(State(pool.clone()), Path(token.clone()))
                .await
                .unwrap_err()
                .0,
            StatusCode::NOT_FOUND
        );
        let reenabled = publish(
            headers("owner"),
            State(pool.clone()),
            Path(2026),
            Json(report(3)),
        )
        .await
        .unwrap()
        .0;
        assert_ne!(reenabled["token"], token);
        sqlx::query("DELETE FROM users WHERE id=1")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            public_snapshot(
                State(pool.clone()),
                Path(reenabled["token"].as_str().unwrap().into())
            )
            .await
            .unwrap_err()
            .0,
            StatusCode::NOT_FOUND
        );
        pool.close().await;
    }
}
