//! Private listening reports. Calendar dates and activity buckets use UTC.
use axum::{
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth::AuthUser;

#[derive(Deserialize)]
pub struct ReportQuery {
    pub start: String,
    pub end: String,
}

#[derive(Debug)]
pub(super) struct DateRange {
    start: i64,
    end_exclusive: i64,
}

impl DateRange {
    pub(super) fn parse(start: &str, end: &str) -> Result<Self, &'static str> {
        fn date(value: &str) -> Result<NaiveDate, &'static str> {
            let parsed = NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .map_err(|_| "Dates must be valid YYYY-MM-DD dates")?;
            if parsed.format("%Y-%m-%d").to_string() != value {
                return Err("Dates must use YYYY-MM-DD format");
            }
            Ok(parsed)
        }
        let start = date(start)?;
        let end = date(end)?;
        if end < start {
            return Err("End date must be on or after start date");
        }
        if (end - start).num_days() >= 3660 {
            return Err("Choose a range of at most 3660 days");
        }
        let end_exclusive = end.succ_opt().ok_or("End date is out of range")?;
        Ok(Self {
            start: start.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp(),
            end_exclusive: end_exclusive
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .timestamp(),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Totals {
    plays: i64,
    artists: i64,
    tracks: i64,
    albums: i64,
    recorded_seconds: i64,
    plays_with_duration: i64,
    active_days: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RankedArtist {
    name: String,
    count: i64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct RankedTrack {
    artist: String,
    track: String,
    count: i64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct RankedAlbum {
    artist: String,
    album: String,
    count: i64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Activity {
    date: String,
    count: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ArtistDays {
    name: String,
    days: i64,
    plays: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ListeningStreak {
    days: i64,
    start: String,
    end: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Comeback {
    artist: String,
    gap_days: i64,
    previous_date: String,
    return_date: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct OneDayObsession {
    artist: String,
    date: String,
    plays: i64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct NewRegular {
    artist: String,
    days: i64,
    plays: i64,
    first_date: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct DeepDive {
    artist: String,
    tracks: i64,
    plays: i64,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct ArtistStreak {
    artist: String,
    #[serde(flatten)]
    streak: ListeningStreak,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct MonthlyEra {
    month: String,
    artist: Option<String>,
    plays: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ReportData {
    comeback: Option<Comeback>,
    one_day_obsession: Option<OneDayObsession>,
    new_regular: Option<NewRegular>,
    deep_dive: Option<DeepDive>,
    artist_streak: Option<ArtistStreak>,
    monthly_eras: Vec<MonthlyEra>,
    artist_days: Vec<ArtistDays>,
    longest_streak: Option<ListeningStreak>,
    busiest_day: Option<Activity>,
    totals: Totals,
    top_artists: Vec<RankedArtist>,
    top_tracks: Vec<RankedTrack>,
    top_albums: Vec<RankedAlbum>,
    activity: Vec<Activity>,
}

#[derive(Serialize, Deserialize)]
pub struct Report {
    pub(super) schema_version: u8,
    pub(super) start: String,
    pub(super) end: String,
    pub(super) timezone: String,
    generated_at: i64,
    #[serde(flatten)]
    data: ReportData,
}

#[derive(Serialize)]
pub struct ReportError {
    error: String,
}
type ApiError = (StatusCode, Json<ReportError>);
fn error(status: StatusCode, message: &str) -> ApiError {
    (
        status,
        Json(ReportError {
            error: message.into(),
        }),
    )
}

async fn load_report(
    pool: &PgPool,
    user_id: i64,
    range: &DateRange,
    now: i64,
) -> Result<ReportData, sqlx::Error> {
    // One statement gives all aggregates a consistent database snapshot.
    let data: sqlx::types::Json<ReportData> = sqlx::query_scalar(include_str!("report.sql"))
        .bind(user_id)
        .bind(range.start)
        .bind(range.end_exclusive)
        .bind(now)
        .fetch_one(pool)
        .await?;
    Ok(data.0)
}

pub async fn listening_report(
    headers: HeaderMap,
    State(pool): State<PgPool>,
    Query(query): Query<ReportQuery>,
) -> Result<Json<Report>, ApiError> {
    let user = AuthUser::from_headers(&pool, &headers)
        .await
        .map_err(|status| error(status, "Unable to authenticate request"))?;
    let range = DateRange::parse(&query.start, &query.end)
        .map_err(|message| error(StatusCode::BAD_REQUEST, message))?;
    let generated_at = Utc::now().timestamp();
    let data = load_report(&pool, user.id, &range, generated_at)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Listening report query failed");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Unable to generate listening report",
            )
        })?;
    Ok(Json(Report {
        schema_version: 1,
        start: query.start,
        end: query.end,
        timezone: "UTC".into(),
        generated_at,
        data,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inclusive_dates_and_leap_days() {
        let range = DateRange::parse("2024-02-28", "2024-03-01").unwrap();
        assert_eq!(range.end_exclusive - range.start, 3 * 86400);
        let day = DateRange::parse("2026-12-31", "2026-12-31").unwrap();
        assert_eq!(day.end_exclusive - day.start, 86400);
        assert_eq!(
            day.end_exclusive,
            DateRange::parse("2027-01-01", "2027-01-01").unwrap().start
        );
    }

    #[test]
    fn rejects_invalid_reversed_and_unbounded_ranges() {
        for (start, end) in [
            ("2026-02-29", "2026-03-01"),
            ("2026-1-01", "2026-01-02"),
            ("2026-02-01", "2026-01-01"),
            ("2000-01-01", "2026-01-01"),
            ("garbage", "2026-01-01"),
        ] {
            assert!(DateRange::parse(start, end).is_err());
        }
    }

    // Run explicitly against a disposable PostgreSQL database, never production.
    #[tokio::test]
    #[ignore = "requires SCROB_TEST_DATABASE_URL pointing to a disposable database"]
    async fn postgres_report_boundaries_isolation_and_totals() {
        let url = std::env::var("SCROB_TEST_DATABASE_URL").unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .unwrap();
        // A temporary table shadows any permanent table on this connection.
        sqlx::query("CREATE TEMP TABLE scrobs (user_id bigint, artist text, track text, album text, duration bigint, timestamp bigint)")
            .execute(&pool).await.unwrap();
        let range = DateRange::parse("2026-01-01", "2026-01-03").unwrap();
        for (user, artist, track, album, duration, timestamp) in [
            (
                1,
                "Alpha",
                "Same",
                Some("Record"),
                Some(120_i64),
                range.start,
            ),
            (1, "Alpha", "Same", Some("Record"), None, range.start + 1),
            (
                1,
                "Beta",
                "Same",
                Some("Record"),
                Some(180),
                range.end_exclusive - 1,
            ),
            (
                1,
                "Beta",
                "Other",
                Some(" "),
                Some(-5),
                range.end_exclusive - 2,
            ),
            (2, "Private", "Secret", None, Some(999), range.start),
            (1, "Before", "No", None, None, range.start - 1),
            (1, "After", "No", None, None, range.end_exclusive),
        ] {
            sqlx::query("INSERT INTO scrobs VALUES ($1,$2,$3,$4,$5,$6)")
                .bind(user as i64)
                .bind(artist)
                .bind(track)
                .bind(album)
                .bind(duration)
                .bind(timestamp)
                .execute(&pool)
                .await
                .unwrap();
        }
        let report = load_report(&pool, 1, &range, range.end_exclusive)
            .await
            .unwrap();
        assert_eq!(report.totals.plays, 4);
        assert_eq!(report.totals.artists, 2);
        assert_eq!(report.totals.tracks, 3);
        assert_eq!(report.totals.albums, 2);
        assert_eq!(report.totals.recorded_seconds, 300);
        assert_eq!(report.totals.plays_with_duration, 2);
        assert_eq!(report.totals.active_days, 2);
        assert_eq!(
            report.activity.iter().map(|d| d.count).collect::<Vec<_>>(),
            vec![2, 0, 2]
        );
        assert_eq!(report.top_artists[0].name, "Alpha"); // deterministic ties
        assert_eq!(report.top_tracks[0].count, 2);
        assert_eq!(report.top_albums.len(), 2);
        let partial = load_report(&pool, 1, &range, range.start).await.unwrap();
        assert_eq!(partial.totals.plays, 1); // future timestamps excluded
        let empty = load_report(&pool, 99, &range, range.end_exclusive)
            .await
            .unwrap();
        assert_eq!(empty.totals.plays, 0);
        assert_eq!(empty.totals.recorded_seconds, 0);
        assert!(empty.top_artists.is_empty());
        assert_eq!(empty.activity.len(), 3);
        assert!(empty.longest_streak.is_none());
        assert!(empty.busiest_day.is_none());
        assert!(empty.artist_days.is_empty());
        assert_eq!(report.artist_days[0].days, 1); // repeat plays count once per day
        assert_eq!(report.longest_streak.as_ref().unwrap().days, 1);
        assert_eq!(report.longest_streak.as_ref().unwrap().start, "2026-01-01");
        assert_eq!(report.busiest_day.as_ref().unwrap().date, "2026-01-01");

        // Cross-month leap-day streaks, duplicate plays, gaps, ties, and clipping.
        for (date, artist, repeats) in [
            ("2024-02-27", "Repeat", 1),
            ("2024-02-28", "Repeat", 5),
            ("2024-02-29", "Daily", 1),
            ("2024-03-01", "Daily", 1),
            ("2024-03-03", "Daily", 1),
            ("2024-03-04", "Daily", 1),
            ("2024-03-05", "Daily", 1),
            ("2024-03-06", "Daily", 1),
        ] {
            let timestamp = DateRange::parse(date, date).unwrap().start;
            for _ in 0..repeats {
                sqlx::query("INSERT INTO scrobs VALUES (3,$1,'Track',NULL,NULL,$2)")
                    .bind(artist)
                    .bind(timestamp)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        }
        let clipped = DateRange::parse("2024-02-28", "2024-03-05").unwrap();
        let highlights = load_report(&pool, 3, &clipped, clipped.end_exclusive)
            .await
            .unwrap();
        let streak = highlights.longest_streak.unwrap();
        assert_eq!(streak.days, 3);
        assert_eq!(streak.start, "2024-02-28"); // earliest of two equal streaks
        assert_eq!(streak.end, "2024-03-01");
        assert_eq!(highlights.busiest_day.unwrap().count, 5);
        assert_eq!(highlights.artist_days[0].name, "Daily");
        assert_eq!(highlights.artist_days[0].days, 5);
        assert_eq!(highlights.artist_days[1].days, 1);
        assert_eq!(highlights.artist_days[1].plays, 5);
        let single = DateRange::parse("2024-02-28", "2024-02-28").unwrap();
        let one_day = load_report(&pool, 3, &single, single.end_exclusive)
            .await
            .unwrap();
        assert_eq!(one_day.longest_streak.unwrap().days, 1);

        // Exercise authentication and the handler against temporary auth tables.
        sqlx::query("CREATE TEMP TABLE users (id bigint, username text NOT NULL, password_hash text NOT NULL, is_admin boolean NOT NULL, is_private boolean NOT NULL, created_at bigint NOT NULL)")
            .execute(&pool).await.unwrap();
        sqlx::query("CREATE TEMP TABLE api_tokens (user_id bigint, token text, revoked boolean, last_used_at bigint)")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO users VALUES (1, 'fixture', '', false, true, 0)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO api_tokens VALUES (1, 'fixture-token', false, NULL)")
            .execute(&pool)
            .await
            .unwrap();
        let query = || {
            Query(ReportQuery {
                start: "2026-01-01".into(),
                end: "2026-01-03".into(),
            })
        };
        let unauthenticated =
            listening_report(HeaderMap::new(), State(pool.clone()), query()).await;
        assert_eq!(unauthenticated.err().unwrap().0, StatusCode::UNAUTHORIZED);
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer fixture-token".parse().unwrap());
        let response = listening_report(headers.clone(), State(pool.clone()), query())
            .await
            .ok()
            .unwrap();
        assert_eq!(response.0.data.totals.plays, 4);
        assert_eq!(response.0.timezone, "UTC");
        let invalid = listening_report(
            headers.clone(),
            State(pool.clone()),
            Query(ReportQuery {
                start: "2026-02-30".into(),
                end: "2026-03-01".into(),
            }),
        )
        .await;
        assert_eq!(invalid.err().unwrap().0, StatusCode::BAD_REQUEST);
        sqlx::query("UPDATE api_tokens SET revoked = true")
            .execute(&pool)
            .await
            .unwrap();
        let revoked = listening_report(headers, State(pool.clone()), query()).await;
        assert_eq!(revoked.err().unwrap().0, StatusCode::UNAUTHORIZED);
        pool.close().await;
    }
    #[tokio::test]
    #[ignore = "requires SCROB_TEST_DATABASE_URL pointing to a disposable database"]
    async fn postgres_report_stories_use_history_and_respect_boundaries() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&std::env::var("SCROB_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        sqlx::query("CREATE TEMP TABLE scrobs (user_id bigint, artist text, track text, album text, duration bigint, timestamp bigint)")
            .execute(&pool).await.unwrap();
        for (user, date, artist, track, repeats) in [
            (1, "2025-09-03", "Old favorite", "Song", 3),
            (1, "2026-01-10", "Old favorite", "Song", 1),
            (1, "2026-01-11", "Old favorite", "Song", 1),
            (1, "2026-01-02", "Inside", "Song", 3),
            (1, "2026-04-20", "Inside", "Song", 1),
            (1, "2026-02-01", "New", "A", 1),
            (1, "2026-02-02", "New", "B", 1),
            (1, "2026-02-03", "New", "C", 1),
            (1, "2026-02-03", "New", "A", 1),
            (1, "2024-01-01", "One-off", "Song", 1),
            (1, "2026-01-15", "One-off", "Song", 1),
            (1, "2026-01-01", "Threshold", "Song", 3),
            (1, "2026-01-31", "Threshold", "Song", 1),
            (1, "2025-12-31", "Obsession", "Song", 1),
            (1, "2026-02-20", "Obsession", "Song", 9),
            // Another user's earlier play must not disqualify a new regular.
            (2, "2025-01-01", "New", "Song", 10),
            (2, "2026-03-01", "Private", "Song", 100),
            // Post-range plays must not affect the story or create a new era.
            (1, "2026-05-01", "Future", "Song", 100),
            // Reverse insertion order to exercise deterministic alphabetical ties.
            (5, "2026-01-01", "Zulu", "A", 1),
            (5, "2026-01-01", "Zulu", "B", 1),
            (5, "2026-01-02", "Zulu", "A", 1),
            (5, "2026-01-01", "Alpha", "A", 1),
            (5, "2026-01-01", "Alpha", "B", 1),
            (5, "2026-01-02", "Alpha", "A", 1),
        ] {
            let timestamp = DateRange::parse(date, date).unwrap().start;
            for _ in 0..repeats {
                sqlx::query("INSERT INTO scrobs VALUES ($1,$2,$3,NULL,NULL,$4)")
                    .bind(user as i64)
                    .bind(artist)
                    .bind(track)
                    .bind(timestamp)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        }
        let range = DateRange::parse("2026-01-01", "2026-04-30").unwrap();
        let report = load_report(&pool, 1, &range, range.end_exclusive)
            .await
            .unwrap();
        let comeback = report.comeback.unwrap();
        assert_eq!(comeback.artist, "Old favorite");
        assert_eq!(comeback.gap_days, 129);
        assert_eq!(comeback.previous_date, "2025-09-03");
        assert_eq!(comeback.return_date, "2026-01-10");
        let obsession = report.one_day_obsession.unwrap();
        assert_eq!(obsession.artist, "Obsession");
        assert_eq!(obsession.plays, 9);
        let regular = report.new_regular.unwrap();
        assert_eq!(regular.artist, "New");
        assert_eq!(regular.days, 3);
        assert_eq!(regular.first_date, "2026-02-01");
        assert_eq!(regular.plays, 4);
        let dive = report.deep_dive.unwrap();
        assert_eq!(dive.artist, "New");
        assert_eq!(dive.tracks, 3);
        let streak = report.artist_streak.unwrap();
        assert_eq!(streak.artist, "New");
        assert_eq!(streak.streak.days, 3);
        assert_eq!(streak.streak.end, "2026-02-03");
        assert_eq!(report.monthly_eras.len(), 4);
        assert_eq!(report.monthly_eras[0].artist.as_deref(), Some("Threshold"));
        assert_eq!(report.monthly_eras[1].artist.as_deref(), Some("Obsession"));
        assert_eq!(report.monthly_eras[2].artist, None);
        assert_eq!(report.monthly_eras[2].plays, 0);
        assert_eq!(report.monthly_eras[3].artist.as_deref(), Some("Inside"));

        let threshold = DateRange::parse("2026-01-31", "2026-01-31").unwrap();
        let exact = load_report(&pool, 1, &threshold, range.end_exclusive)
            .await
            .unwrap();
        assert_eq!(exact.comeback.unwrap().gap_days, 30);
        assert!(exact.one_day_obsession.is_none());
        assert!(exact.artist_streak.is_none());
        assert!(exact.deep_dive.is_none());
        assert!(exact.new_regular.is_none());
        let partial = DateRange::parse("2026-04-01", "2026-04-20").unwrap();
        let inside = load_report(&pool, 1, &partial, range.end_exclusive)
            .await
            .unwrap();
        assert_eq!(inside.comeback.unwrap().artist, "Inside");
        let before_return = DateRange::parse("2026-01-09", "2026-01-09").unwrap().start;
        let early = load_report(&pool, 1, &range, before_return).await.unwrap();
        assert!(early.comeback.is_none());
        assert_eq!(early.monthly_eras[1].artist, None);

        let empty = load_report(&pool, 99, &range, range.end_exclusive)
            .await
            .unwrap();
        assert!(empty.comeback.is_none());
        assert!(empty.one_day_obsession.is_none());
        assert!(empty.new_regular.is_none());
        assert!(empty.deep_dive.is_none());
        assert!(empty.artist_streak.is_none());
        assert!(empty
            .monthly_eras
            .iter()
            .all(|m| m.artist.is_none() && m.plays == 0));
        let ties = load_report(&pool, 5, &range, range.end_exclusive)
            .await
            .unwrap();
        assert_eq!(ties.one_day_obsession.unwrap().artist, "Alpha");
        assert_eq!(ties.new_regular.unwrap().artist, "Alpha");
        assert_eq!(ties.deep_dive.unwrap().artist, "Alpha");
        assert_eq!(ties.artist_streak.unwrap().artist, "Alpha");
        assert_eq!(ties.monthly_eras[0].artist.as_deref(), Some("Alpha"));
        pool.close().await;
    }
}
