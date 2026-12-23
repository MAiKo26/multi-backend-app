# Rust Backend (Axum + SQLx + PostgreSQL)

An idiomatic Rust implementation of the multi-backend-app API. It mirrors the Express backend's
schema, seed data and response shapes, while exposing the full route surface the frontend expects
on `http://localhost:3636` (and WebSocket `ws://localhost:3636`).

If you are coming from TypeScript, the mental model is:

| Express / TypeScript | Rust / Axum |
|----------------------|-------------|
| `express()` app + routers | `axum::Router` built in `src/lib.rs` |
| Middleware chain (`app.use(...)`) | Tower `Layer`s (`CorsLayer`, `TraceLayer`, `GovernorLayer`, `DefaultBodyLimit`) |
| `authenticateToken` middleware | `AuthUser` / `AdminUser` extractors in `src/auth/mod.rs` |
| `req.body` + Zod/manual checks | `ApiJson<T>` extractor + explicit validation in handlers |
| Drizzle query builder | `sqlx::query` / `query_as` with runtime-checked SQL |
| `res.status(x).json(...)` | `Result<Json<T>, AppError>` / `(StatusCode, Json<T>)` |
| `throw new CustomError(...)` | `AppError` enum mapped to `{ "message": "..." }` |
| `ws` server | `axum::extract::ws` + `tokio::sync::broadcast` (`src/chat.rs`) |
| `dotenv` | `dotenvy` + `Config::from_env()` |

## Layout

```
src/
  main.rs            binary bootstrap: tracing, config, DB connect, schema, seed, serve
  lib.rs             module exports + build_router(AppState) (all routes & layers)
  config.rs          environment configuration
  state.rs           AppState { pool, config, email, chat }
  error.rs           AppError -> HTTP status + JSON { message }
  extract.rs         ApiJson extractor (JSON errors in the app's shape)
  models.rs          serde/sqlx structs (camelCase JSON)
  validation.rs      email validation/normalisation
  upload.rs          multipart filename sanitisation + saving to disk
  email.rs           lettre SMTP sender with dev log fallback
  activity.rs        best-effort activity logging
  chat.rs            per-room broadcast hub
  auth/              JWT, bcrypt, AuthUser/AdminUser extractors
  db/                pool, idempotent schema DDL, seed data
  handlers/          auth, users, profile, activity, teams, projects, tasks, chat, upload
tests/
  router.rs          middleware/router tests (no live DB required)
  db_integration.rs  opt-in PostgreSQL test (`#[ignore]`)
```

## Running

1. Start PostgreSQL (from the repository root):

   ```bash
   cd backend
   docker compose up -d
   ```

   This provides `postgres://admin:password@localhost:5432/mydb`.

2. Configure (optional, defaults work with docker compose):

   ```bash
   cd backend/rust
   cp .env.example .env
   ```

3. Run:

   ```bash
   cargo run
   ```

   On startup the server connects to PostgreSQL, applies idempotent `CREATE TABLE IF NOT EXISTS`
   DDL for all 15 tables, seeds demo data if `users` is empty, and listens on port `3636`.

### Environment variables

| Variable | Default | Purpose |
|----------|---------|---------|
| `PORT` | `3636` | HTTP/WS listen port (matches frontend + Express) |
| `DATABASE_URL` | `postgres://admin:password@localhost:5432/mydb` | PostgreSQL connection string |
| `JWT_SECRET` | `supersecret` | HS256 signing secret; set a strong value outside local dev |
| `BASE_WEBSITE_URL` | `http://localhost:5173` | Base URL used to build verification/reset links |
| `CORS_ORIGIN` | `http://localhost:5173` | Allowed browser origin (credentials enabled) |
| `UPLOAD_DIR` | `<repo>/backend/uploads` | Shared upload directory, served at `/uploads` |
| `SMTP_HOST` | unset | SMTP host; when unset emails are logged instead of sent |
| `SMTP_PORT` | `587` | SMTP port |
| `SMTP_USER` | unset | SMTP username / default sender |
| `SMTP_PASS` (or `SMTP_PASSWORD`) | unset | SMTP password |
| `SMTP_FROM` | `SMTP_USER` or `no-reply@localhost` | From address |
| `RUST_LOG` | `rust_backend=info,tower_http=info` | `tracing-subscriber` filter |

## Seed data

Mirrors `backend/express/src/db/seed.ts` (password for every seeded user is `123456789`):

- `admin@example.com` (admin), `manager@example.com`, `dev1@example.com`, `dev2@example.com`,
  `tester@example.com`
- Teams, team members, projects (`proj-fe-1`, `proj-be-1`, `proj-qa-1`), tasks (`task-1..3`),
  comments, stars, notifications and activity history
- `general` chat room with sample messages

Seeding is skipped when users already exist, so it is safe across restarts.

## API surface

All responses use JSON. Errors are `{ "message": "..." }` with the Express status codes.
Protected routes expect `Authorization: Bearer <token>`.

| Area | Routes |
|------|--------|
| Auth | `POST /auth/register` (multipart), `POST /auth/login`, `POST /auth/logout`, `POST /auth/register/verification`, `POST /auth/password-reset`, `POST /auth/password-reset/verification`, `POST /auth/password-reset/confirmation` |
| Users | `GET /users`, `POST /users`, `GET /users/byteam/:teamId`, `GET /users/online`, `GET /users/bysession/:session`, `GET/PATCH/DELETE /users/:id` (email as `:id`) |
| Teams | `GET /teams` (admin), `POST /teams` (admin), `PUT/DELETE /teams/:id` (admin), `POST /teams/members` (admin), `GET /teams/byuser/:email` |
| Projects | `GET /projects/:teamId`, `POST /projects`, `POST /projects/members`, `DELETE /projects/:projectId` |
| Tasks | `GET /tasks`, `POST /tasks`, `GET /tasks/project/:projectId`, `PUT/DELETE /tasks/:taskId`, `POST /tasks/comments/:taskId`, `POST /tasks/star/:taskId` |
| Profile | `GET /profile`, `PUT /profile` (multipart), `PUT /profile/password`, `PUT /profile/settings` |
| Activity | `GET /activity`, `GET /activity/user/:email` |
| Chat | `GET /chat/history/:roomId`, `WS /chat`, `WS /chat/`, `WS /chat/:roomId` |
| Uploads | `POST /upload/avatar` (multipart `file` or `avatar`) -> `{ fileName, path }`; static files at `/uploads/*` |

### Auth behaviour

- HS256 JWT, 1 hour expiry, persisted in `sessions` (`session_id` is the token).
- Passwords hashed with bcrypt cost 10.
- Account locks for 15 minutes after 5 failed password attempts.
- Login rejects unverified users until `POST /auth/register/verification` succeeds.
- Missing token -> `401 "No Token Provided"`; invalid/expired token -> `403 "Invalid Token"`;
  non-admin on admin routes -> `403 "Admin access required"`.
- When SMTP is not configured, verification and reset links are written to the log (`tracing::info`)
  so local development and the frontend flows still work.

### WebSocket chat

- Connect to `ws://localhost:3636/chat/general` (or `/chat/` / `/chat` for `general`).
- Send JSON `{ "content": "...", "roomId": "general", "senderId": "user@example.com", "createdAt": "..." }`.
- The server persists the message (creating the room row if needed) and rebroadcasts the original
  payload to other clients in the same room; the sender does not receive its own echo.

### Rate limiting, CORS, uploads

- Global API limiter: 10,000 requests / 10 minutes per IP (Express `apiLimiter`).
- Auth limiter on `/auth/*`: 20 requests / hour per IP (Express `authLimiter`), layered on top of
  the API limiter. Both return `429` with `{ "message": "..." }`.
- CORS allows `CORS_ORIGIN` (default `http://localhost:5173`) with credentials and
  `GET/POST/PUT/PATCH/DELETE/OPTIONS`.
- Body limit is 12 MB; uploads are capped at 10 MB, filenames are sanitised and timestamped, and
  saved to `UPLOAD_DIR` (served at `/uploads`).
- Unknown routes return `404 { "message": "Route not found" }`.

## Intentional differences from Express

- `POST /tasks/star/:taskId` also updates `tasks.stars` (Express only toggled `starred_tasks`),
  keeping the stored count consistent with the relation table for UI accuracy.
- `PUT /tasks/:taskId` accepts partial updates (`name` / `description` / `finished` optional) and
  clears `finishedBy` when a task is reopened.
- Team/project/task creation returns `404`/`400` with clear messages on missing parents instead of
  surfacing raw foreign-key errors.
- Startup applies schema DDL directly instead of relying on a separate migration runner; the DDL is
  designed to match the Drizzle schema exactly.

## Testing

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Unit tests cover JWT roundtrip/expiry/wrong-secret, bcrypt cost and verification, upload filename
sanitisation/validation/saving, config, validation and error mapping. Router tests cover 404 JSON,
401/403 auth extractors, admin enforcement, CORS preflight and the auth rate limiter (429) using a
lazy pool, so they need no database.

To run the opt-in PostgreSQL integration tests, point `TEST_DATABASE_URL` at a disposable
database. The tests seed it and create/delete rows (including users, teams, projects, tasks and
chat messages):

```powershell
# from backend/ (one-time: create the disposable database)
docker compose exec -T postgresdb psql -U admin -d postgres -c "CREATE DATABASE mydb_test"

# from backend/rust/
$env:TEST_DATABASE_URL = "postgres://admin:password@localhost:5432/mydb_test"
cargo test --test db_integration -- --ignored
```

The ignored suite covers:

1. `schema_seed_and_seed_queries_work` — idempotent DDL + seed and seeded row counts.
2. `api_flows_against_real_database` — admin/non-admin auth, user creation, team/project/task CRUD,
   comments, star toggling (including `stars` count sync), profile/settings/multipart update,
   activity logging, upload + `/uploads` static serving, chat history and cleanup.
3. `websocket_chat_broadcasts_and_persists` — starts the router on an ephemeral port, connects two
   WebSocket clients (`/chat/general` and `/chat/`), verifies broadcast delivery, no sender echo,
   and persistence in `chat_messages`.

The same flows were also exercised against the running binary via HTTP/WebSocket smoke scripts
(43 checks total) while Docker was available.
