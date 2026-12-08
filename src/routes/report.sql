WITH selected AS MATERIALIZED (
    SELECT artist, track, album, duration,
           (to_timestamp(timestamp) AT TIME ZONE 'UTC')::date AS day
    FROM scrobs
    WHERE user_id = $1 AND timestamp >= $2 AND timestamp < $3
      AND timestamp <= $4
), totals AS (
    SELECT count(*) AS plays, count(DISTINCT artist) AS artists,
           count(DISTINCT (artist, track)) AS tracks,
           count(DISTINCT (artist, album))
               FILTER (WHERE album IS NOT NULL AND btrim(album) <> '') AS albums,
           coalesce(sum(duration) FILTER (WHERE duration > 0), 0)::bigint AS recorded_seconds,
           count(*) FILTER (WHERE duration > 0) AS plays_with_duration,
           count(DISTINCT day) AS active_days
    FROM selected
), artists AS (
    SELECT artist AS name, count(*) AS count FROM selected
    GROUP BY artist ORDER BY count DESC, artist COLLATE "C" LIMIT 10
), tracks AS (
    SELECT artist, track, count(*) AS count FROM selected
    GROUP BY artist, track
    ORDER BY count DESC, artist COLLATE "C", track COLLATE "C" LIMIT 10
), albums AS (
    SELECT artist, album, count(*) AS count FROM selected
    WHERE album IS NOT NULL AND btrim(album) <> ''
    GROUP BY artist, album
    ORDER BY count DESC, artist COLLATE "C", album COLLATE "C" LIMIT 10
), days AS (
    SELECT (to_timestamp($2) AT TIME ZONE 'UTC')::date + n AS day
    FROM generate_series(0,
        (to_timestamp($3) AT TIME ZONE 'UTC')::date -
        (to_timestamp($2) AT TIME ZONE 'UTC')::date - 1) AS n
), daily_counts AS (
    SELECT day, count(*) AS count FROM selected GROUP BY day
), artist_days AS (
    SELECT artist AS name, count(DISTINCT day) AS days, count(*) AS plays
    FROM selected GROUP BY artist
    ORDER BY days DESC, plays DESC, artist COLLATE "C" LIMIT 10
), artist_daily AS MATERIALIZED (
    SELECT artist, day, count(*) AS plays FROM selected GROUP BY artist, day
), earlier AS MATERIALIZED (
    -- Only the signed-in user's earlier history, for artists in this report.
    -- Aggregate before windowing so long histories do not expand the report.
    SELECT s.artist, count(*) AS plays,
           (to_timestamp(max(s.timestamp)) AT TIME ZONE 'UTC')::date AS day
    FROM scrobs s
    WHERE s.user_id = $1 AND s.timestamp < $2
      AND s.artist IN (SELECT artist FROM artist_daily)
    GROUP BY s.artist
), artist_visits AS (
    SELECT artist, day, plays FROM earlier
    UNION ALL
    SELECT artist, day, plays FROM artist_daily
), return_candidates AS (
    SELECT artist, day,
           lag(day) OVER artist_history AS previous_day,
           sum(plays) OVER (PARTITION BY artist ORDER BY day
               ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING) AS previous_plays
    FROM artist_visits
    WINDOW artist_history AS (PARTITION BY artist ORDER BY day)
), comeback AS (
    SELECT artist, day - previous_day AS gap_days,
           to_char(previous_day, 'YYYY-MM-DD') AS previous_date,
           to_char(day, 'YYYY-MM-DD') AS return_date
    FROM return_candidates
    WHERE day >= (to_timestamp($2) AT TIME ZONE 'UTC')::date
      AND previous_plays >= 3 AND day - previous_day >= 30
    ORDER BY gap_days DESC, day, artist COLLATE "C" LIMIT 1
), obsession AS (
    SELECT artist, to_char(day, 'YYYY-MM-DD') AS date, plays
    FROM artist_daily WHERE plays >= 2
    ORDER BY plays DESC, day, artist COLLATE "C" LIMIT 1
), new_regular AS (
    SELECT a.artist, count(*) AS days, sum(a.plays)::bigint AS plays,
           to_char(min(a.day), 'YYYY-MM-DD') AS first_date
    FROM artist_daily a
    WHERE NOT EXISTS (SELECT 1 FROM earlier e WHERE e.artist = a.artist)
    GROUP BY a.artist HAVING count(*) >= 2
    ORDER BY days DESC, plays DESC, a.artist COLLATE "C" LIMIT 1
), deep_dive AS (
    SELECT artist, count(DISTINCT track) AS tracks, count(*) AS plays
    FROM selected GROUP BY artist HAVING count(DISTINCT track) >= 2
    ORDER BY tracks DESC, plays DESC, artist COLLATE "C" LIMIT 1
), artist_streak_groups AS (
    SELECT artist, day,
           day - (row_number() OVER (PARTITION BY artist ORDER BY day))::integer AS streak_group
    FROM artist_daily
), artist_streak AS (
    SELECT artist, count(*) AS days,
           to_char(min(day), 'YYYY-MM-DD') AS start,
           to_char(max(day), 'YYYY-MM-DD') AS end
    FROM artist_streak_groups GROUP BY artist, streak_group
    HAVING count(*) >= 2
    ORDER BY days DESC, min(day), artist COLLATE "C" LIMIT 1
), monthly_artists AS (
    SELECT to_char(day, 'YYYY-MM') AS month, artist, count(*) AS plays
    FROM selected GROUP BY month, artist
), monthly_ranked AS (
    SELECT *, row_number() OVER (
        PARTITION BY month ORDER BY plays DESC, artist COLLATE "C"
    ) AS rank FROM monthly_artists
), months AS (
    SELECT DISTINCT to_char(day, 'YYYY-MM') AS month FROM days
), monthly_eras AS (
    SELECT months.month, monthly_ranked.artist, coalesce(monthly_ranked.plays, 0) AS plays
    FROM months LEFT JOIN monthly_ranked
      ON months.month = monthly_ranked.month AND monthly_ranked.rank = 1
    ORDER BY months.month
), streak_groups AS (
    SELECT day, day - (row_number() OVER (ORDER BY day))::integer AS streak_group
    FROM daily_counts
), streaks AS (
    SELECT count(*) AS days, to_char(min(day), 'YYYY-MM-DD') AS start,
           to_char(max(day), 'YYYY-MM-DD') AS end
    FROM streak_groups GROUP BY streak_group
    ORDER BY days DESC, min(day) LIMIT 1
), busiest AS (
    SELECT to_char(day, 'YYYY-MM-DD') AS date, count
    FROM daily_counts ORDER BY count DESC, day LIMIT 1
), activity AS (
    SELECT to_char(days.day, 'YYYY-MM-DD') AS date,
           coalesce(daily_counts.count, 0) AS count
    FROM days LEFT JOIN daily_counts USING (day)
    ORDER BY days.day
)
SELECT jsonb_build_object(
    'comeback', (SELECT to_jsonb(comeback) FROM comeback),
    'one_day_obsession', (SELECT to_jsonb(obsession) FROM obsession),
    'new_regular', (SELECT to_jsonb(new_regular) FROM new_regular),
    'deep_dive', (SELECT to_jsonb(deep_dive) FROM deep_dive),
    'artist_streak', (SELECT to_jsonb(artist_streak) FROM artist_streak),
    'monthly_eras', (SELECT jsonb_agg(monthly_eras) FROM monthly_eras),
    'artist_days', (SELECT coalesce(jsonb_agg(artist_days), '[]'::jsonb) FROM artist_days),
    'longest_streak', (SELECT to_jsonb(streaks) FROM streaks),
    'busiest_day', (SELECT to_jsonb(busiest) FROM busiest),
    'totals', (SELECT to_jsonb(totals) FROM totals),
    'top_artists', (SELECT coalesce(jsonb_agg(artists), '[]'::jsonb) FROM artists),
    'top_tracks', (SELECT coalesce(jsonb_agg(tracks), '[]'::jsonb) FROM tracks),
    'top_albums', (SELECT coalesce(jsonb_agg(albums), '[]'::jsonb) FROM albums),
    'activity', (SELECT jsonb_agg(activity) FROM activity)
)
