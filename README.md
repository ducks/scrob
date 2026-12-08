# scrob

Self-hosted music scrobble server with REST API.

**New to scrob?** Check out [QUICKSTART.md](QUICKSTART.md) for a step-by-step guide.

**Developing?** See [CLAUDE.md](CLAUDE.md) for architecture notes and best practices.

## Features

- REST API for scrobble submission and statistics
- Token-based authentication
- PostgreSQL database
- Docker support
- Compatible with last-fm-rs client library

## Quick Start with Docker

### Using Docker Compose

```bash
# Build and start
docker-compose up -d

# View logs
docker-compose logs -f

# Stop
docker-compose down
```

The server will be available at `http://localhost:3000`.

### Manual Docker Build

```bash
# Build image
docker build -t scrob .

# Run container
docker run -d \
  -p 3000:3000 \
  -v $(pwd)/data:/app/data \
  --name scrob \
  scrob
```

## Development

### Prerequisites

- Rust 1.82+
- PostgreSQL 12+
- sqlx-cli: `cargo install sqlx-cli --no-default-features --features postgres`

### Setup

```bash
# Create PostgreSQL database
createdb scrob

# Or with custom user:
# createuser -P scrob
# createdb -O scrob scrob

# Install dependencies
cargo build

# Run migrations
export DATABASE_URL="postgres://localhost/scrob"
cargo sqlx migrate run

# Start server
cargo run
```

See [POSTGRES_SETUP.md](POSTGRES_SETUP.md) for detailed PostgreSQL setup instructions.

### Environment Variables

- `DATABASE_URL` - Database connection string (default: `postgres://localhost/scrob`)
- `HOST` - Bind address (default: `127.0.0.1`)
- `PORT` - Port number (default: `3000`)
- `RUST_LOG` - Logging level (default: `scrob=info`)

Example DATABASE_URL formats:
```bash
# Local development
postgres://localhost/scrob

# With authentication
postgres://scrob:password@localhost/scrob

# Remote with SSL
postgres://user:pass@host:5432/scrob?sslmode=require
```

## Creating Users

### Quick Bootstrap (Recommended)

Use the interactive bootstrap script to create a user, login, and get tokens:

```bash
./scripts/bootstrap.sh
```

This handles everything for you and outputs the tokens you need.

### Using Python (requires bcrypt)

```bash
python3 -c "
import psycopg2
import bcrypt
import time

username = 'alice'
password = 'mypassword'
is_admin = True

hash = bcrypt.hashpw(password.encode(), bcrypt.gensalt()).decode()
timestamp = int(time.time())

conn = psycopg2.connect('dbname=scrob user=scrob')
cur = conn.cursor()
cur.execute(
    'INSERT INTO users (username, password_hash, is_admin, created_at) VALUES (%s, %s, %s, %s)',
    (username, hash, is_admin, timestamp)
)
conn.commit()
print(f'User {username} created')
"
```

### Using the helper script

```bash
# Requires Python 3 with bcrypt installed
./scripts/create_user.sh alice mypassword true
```

## REST API

### Authentication

```bash
# Login and get token
curl -X POST http://localhost:3000/login \
  -H "Content-Type: application/json" \
  -d '{"username": "alice", "password": "mypassword"}'

# Response: {"token": "...", "username": "alice", "is_admin": false}
```

Use the returned token in the `Authorization` header for all protected endpoints:
```
Authorization: Bearer <token>
```

### Submit Scrobbles

```bash
curl -X POST http://localhost:3000/scrob \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '[{
    "artist": "Kendrick Lamar",
    "track": "Wesley'\''s Theory",
    "album": "To Pimp a Butterfly",
    "duration": 287,
    "timestamp": 1701619200
  }]'
```

### Get Recent Scrobbles

```bash
curl http://localhost:3000/recent?limit=20 \
  -H "Authorization: Bearer <token>"
```

### Get Top Artists

```bash
curl http://localhost:3000/top/artists?limit=10 \
  -H "Authorization: Bearer <token>"
```

### Get Top Tracks

```bash
curl http://localhost:3000/top/tracks?limit=10 \
  -H "Authorization: Bearer <token>"
```

### Now Playing

```bash
curl -X POST http://localhost:3000/now \
  -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{
    "artist": "Pink Floyd",
    "track": "Time",
    "album": "The Dark Side of the Moon"
  }'
```

## Integration with last-fm-rs

This server is designed to work with the [last-fm-rs](https://github.com/ducks/last-fm-rs) client library in token mode:

```rust
use last_fm_rs::Client;

let client = Client::with_token(
  "http://localhost:3000",
  "your-api-token"
)?;

// Use as normal
client.update_now_playing(&now_playing).await?;
client.scrobble(&scrobbles).await?;
```

## Database Schema

### users
- `id` - Primary key
- `username` - Unique username
- `password_hash` - Bcrypt password hash
- `is_admin` - Admin flag
- `created_at` - Unix timestamp

### api_tokens
- `id` - Primary key
- `user_id` - Foreign key to users
- `token` - Unique token string
- `label` - Optional label (e.g., "desktop", "phone")
- `created_at` - Unix timestamp
- `last_used_at` - Unix timestamp (updated on use)
- `revoked` - Revocation flag

### scrobs
- `id` - Primary key
- `user_id` - Foreign key to users
- `artist` - Artist name
- `track` - Track name
- `album` - Album name (optional)
- `duration` - Duration in seconds (optional)
- `timestamp` - When the track was played (Unix timestamp)
- `created_at` - When the scrobble was recorded (Unix timestamp)

## License

MIT OR Apache-2.0

### Listening reports

`GET /report?start=2026-01-01&end=2026-11-26` requires the usual Bearer
token and reports only the authenticated user's listening history. There is
no public report route. Both dates are inclusive UTC calendar dates in
`YYYY-MM-DD` format. Reversed, invalid, and ranges over 3660 days are rejected.
Future-dated plays are excluded using the response's `generated_at` timestamp.

The version 1 JSON response contains `schema_version`, `start`, `end`,
`timezone` (`UTC`), `generated_at` (Unix seconds), and:

- `totals`: `plays`, `artists`, `tracks`, `albums`, `active_days`,
  `recorded_seconds`, and `plays_with_duration`.
- `top_artists`: up to ten `{name, count}` entries.
- `top_tracks`: up to ten `{artist, track, count}` entries.
- `top_albums`: up to ten `{artist, album, count}` entries.
- `activity`: chronological `{date, count}` entries for every selected day,
  including days with zero plays.

Names are matched exactly; tracks and albums are identified together with
their artist. Blank or missing albums are excluded from album statistics.
Rankings sort by play count, with byte-order names breaking ties. Positive
submitted durations contribute to recorded time; unknown, zero, and negative
durations do not. This is not a measurement of actual time spent listening.
All aggregates use one database snapshot and the existing user/time index.
The query accepts arbitrary date ranges independently of the UI's annual
rewind presentation.

Report date validation tests run with `cargo test`. The PostgreSQL test uses
an isolated temporary table and can be run against a disposable database:

```sh
SCROB_TEST_DATABASE_URL=postgres://localhost/scrob_test \
  cargo test postgres_report -- --ignored
```

Existing SQLx macros require a matching query cache or a `DATABASE_URL` for
compilation, including any local migrations in progress.

Report highlights also include:

- `artist_days`: up to ten `{name, days, plays}` entries, ordered by distinct
  UTC listening days, then plays, then byte-order artist name. Repeat plays
  on the same day count once toward `days`.
- `longest_streak`: `{days, start, end}` for consecutive UTC days with at
  least one play, or `null` for an empty report.
- `busiest_day`: `{date, count}` for the day with the most plays, or `null`.

Streaks are clipped to the requested dates. Ties for longest streak or busiest
day select the earliest occurrence. All highlights reuse the same filtered
snapshot as the existing totals; no extra request or background job is needed.

### Listening stories

The report also returns five nullable story objects and `monthly_eras`:

- `comeback`: `{artist, gap_days, previous_date, return_date}`. The largest
  gap of at least 30 UTC calendar days before a return inside the report,
  with at least three recorded plays before that return. Earlier listening
  can predate the report. Ties choose the earliest return, then artist name.
- `one_day_obsession`: `{artist, date, plays}`. Most plays of one artist in
  one day, minimum two; ties choose the earliest day, then artist name.
- `new_regular`: `{artist, days, plays, first_date}`. No recorded plays before
  the report, and listens on at least two report days. Ranked by days, then
  plays, then artist name. This means first recorded here, not first-ever heard.
- `deep_dive`: `{artist, tracks, plays}`. Most distinct track names for one
  artist, minimum two; ties use plays, then artist name.
- `artist_streak`: `{artist, days, start, end}`. Longest run of consecutive
  listening days for one artist, minimum two. Ties choose earliest start,
  then artist name. Streaks do not extend beyond the report range.
- `monthly_eras`: chronological `{month, artist, plays}` entries. Each month
  gets its most-played artist; tied counts use artist name. Quiet months
  have `artist: null` and zero plays. Partial months use only selected dates.

Artist-name tie breakers use PostgreSQL's C collation. Comeback gaps are date
differences (not the count of intervening silent days). All history lookups
stay within the authenticated account and use the same statement snapshot.
Only relevant artists' pre-range history is aggregated; it does not contribute
to period totals. No background processing or additional client request is
required. Stories without qualifying data are `null`; clients should hide them.

### Public Scrobservations snapshots

Migration `004_rewind_shares.sql` adds one opt-in snapshot per account/year.
Sharing is independent of profile privacy and disabled by default. Endpoints:

- `GET /rewind-shares/year/{year}` (Bearer auth): current sharing status.
- `PUT /rewind-shares/year/{year}` (Bearer auth): publish/replace a snapshot;
  body is the typed JSON from `/report`. Requires schema v1, UTC, January 1
  through a valid date in the specified year. Returns enabled/token/updated_at.
- `DELETE /rewind-shares/year/{year}` (Bearer auth): revoke and delete snapshot.
- `GET /rewind-shares/public/{token}` (no auth): saved report or 404.

Publishing serializes only declared report fields; extra fields are discarded.
Snapshots are user-published content, not verified attestations of listening.
Axum's default JSON body limit applies. Public responses contain report fields,
not user IDs, account tokens, usernames, or raw scrobbles. Text is escaped by
Svelte. Tokens contain 32 OS-random bytes. Refresh keeps the token; revoking then
re-enabling replaces it. Account deletion cascades to snapshots.

Public reads perform only an indexed snapshot lookup. There is no worker,
background aggregation, polling, or model call. The UI's explicit refresh action
requests `/report` once and publishes the result. Private report visits still
calculate on demand. Sharing responses (including errors) use `no-store` and
`X-Robots-Tag: noindex, nofollow, noarchive`; proxies must not override these.
Treat URLs as bearer secrets and avoid logging them at the proxy. Revocation
prevents subsequent reads, not copies already downloaded.

Regression tests include snapshot validation, account isolation, authentication,
refresh stability, revocation, token rotation, account deletion, and public reads
without a usable scrobbles table. Run against a disposable migrated Postgres DB:

```sh
SQLX_OFFLINE=true SCROB_TEST_DATABASE_URL="$TEST_DATABASE_URL" cargo test --locked -- --include-ignored
```

The tests use connection-local temporary tables and do not change real accounts.
