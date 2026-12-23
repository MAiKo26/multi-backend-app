# Rust Backend Implementation TODO

Goal: bring `backend/rust/` to feature parity with the Express backend (canonical schema + response
shapes), while exposing the full route surface of the Go backend and staying drop-in compatible with
the existing frontend (`http://localhost:3636`, `ws://localhost:3636`).

## Locked Conventions

- **Runtime**: Tokio multi-threaded, `axum 0.8` HTTP + WebSocket server.
- **Port**: defaults to `3636` (matches frontend + Express); override with `PORT`.
- **Database**: PostgreSQL via `sqlx 0.9` using **runtime queries** (`sqlx::query` / `query_as`), not
  compile-time macros, so `cargo build` never needs a live database. Schema matches
  `backend/express/src/db/schema.ts` (email is the user primary key, serial team IDs, string
  project/task/comment/activity IDs).
- **Seed**: mirrors `backend/express/src/db/seed.ts` (`admin@example.com`, `manager@example.com`,
  `dev1@example.com`, `dev2@example.com`, `tester@example.com`, password `123456789`), plus the
  `general` chat room from the Go seed. Seeding is skipped when users already exist.
- **Auth**: JWT HS256 (`jsonwebtoken`), 1h expiry, persisted in `sessions`; bcrypt cost 10; account
  locked 15 min after 5 failed attempts; email verification required before login.
- **Errors**: `{ "message": "..." }` JSON bodies (Express shape; frontend reads `message`).
- **IDs**: teams = serial integer; projects/tasks/comments/activity/notifications = UUID hex strings;
  chat messages = serial integer.
- **Testing**: pure unit/router tests always run; DB-backed integration test is opt-in via
  `TEST_DATABASE_URL` (Postgres via `backend/docker-compose.yml`).

## Crates (locked per phase)

| Phase | Crates |
|-------|--------|
| 0. Foundation | `axum 0.8` (ws, multipart), `tokio 1` (full), `tower 0.5` (util), `tower-http 0.7` (cors, fs, trace), `serde 1` + `serde_json 1`, `dotenvy 0.15`, `tracing 0.1` + `tracing-subscriber 0.3` (env-filter), `thiserror 2`, `chrono 0.4` (serde), `uuid 1` (v4, serde) |
| 1. DB + schema + seed | `sqlx 0.9` (runtime-tokio, tls-rustls, postgres, chrono, uuid, derive), `bcrypt 0.19` |
| 2. Auth + email | `jsonwebtoken 12` (`rust_crypto` provider), `bcrypt 0.19`, `lettre 0.11` (tokio1, tokio1-rustls-tls, smtp-transport, builder), `uuid 1` |
| 3. Users/profile/activity | `sqlx`, `axum::extract::Multipart`, `uuid 1` |
| 4. Teams/projects/tasks | `sqlx` (transactions), `uuid 1` |
| 5. Chat/WebSocket | `axum` ws feature, `tokio::sync` broadcast/RwLock, `futures-util 0.3` |
| 6. Uploads/CORS/rate limit | `tower-http` (cors, fs), `axum::extract::Multipart`, `tower_governor 0.8`, `mime_guess 2` |
| 7. Tests/docs/verification | `tower 0.5` (`ServiceExt::oneshot`), `http-body-util 0.1`, `tempfile 3`, `tokio-tungstenite 0.30` (dev) |

## Phases

### Phase 0 — Foundation & configuration
- [x] `Cargo.toml` with locked dependencies and release/dev profiles
- [x] `src/config.rs`: `.env` loading, `PORT` (3636), `DATABASE_URL`, `JWT_SECRET`, SMTP settings,
      `BASE_WEBSITE_URL` (default `http://localhost:5173`), `CORS_ORIGIN`, `UPLOAD_DIR` (default `../uploads`)
- [x] `src/error.rs`: `AppError` enum -> HTTP status + `{ "message": ... }`
- [x] `src/state.rs`: `AppState` (PgPool, config, email, chat hub)
- [x] Module skeleton + `main.rs` bootstrap (tracing, config, DB, seed, router, graceful shutdown)

### Phase 1 — Database schema & seed
- [x] `src/db/mod.rs`: pool creation + idempotent DDL for all 15 tables matching Drizzle schema
- [x] `src/db/seed.rs`: Express-equivalent seed data (users, settings, teams, members, projects,
      tasks, comments, stars, notifications, activities, `general` chat room)
- [x] `src/models.rs`: serde structs with camelCase JSON matching Express/Go responses

### Phase 2 — Authentication & sessions
- [x] `src/auth/jwt.rs`: HS256 encode/decode (`email`, `role`, `exp` 1h), extractor for Bearer token
- [x] `src/auth/password.rs`: bcrypt hash/verify (cost 10)
- [x] `src/email.rs`: lettre SMTP sender; logs/falls back gracefully in dev when SMTP is unconfigured
- [x] `POST /auth/register` (multipart: email, password, name, phoneNumber, optional avatar)
- [x] `POST /auth/login` (lockout after 5 failures/15 min, verified check, session reuse/create)
- [x] `POST /auth/logout` (`{sessionId}`), delete session, log activity
- [x] `POST /auth/register/verification`, `/auth/password-reset`,
      `/auth/password-reset/verification`, `/auth/password-reset/confirmation`
- [x] Auth middleware for protected routes

### Phase 3 — Users, profile, activity
- [x] `GET /users`, `POST /users`, `GET /users/byteam/:teamId`, `GET /users/online`
- [x] `GET/PATCH/DELETE /users/:id` (email as `:id`, since schema has no numeric user ID)
- [x] `GET /users/bysession/:session`
- [x] `GET /profile`, `PUT /profile` (multipart), `PUT /profile/password`, `PUT /profile/settings`
- [x] `GET /activity`, `GET /activity/user/:email` (include `users` object)

### Phase 4 — Teams, projects, tasks
- [x] `GET/POST /teams`, `PUT/DELETE /teams/:id`, `POST /teams/members` (admin only),
      `GET /teams/byuser/:email`
- [x] `GET /projects/:teamId`, `POST /projects`, `POST /projects/members`, `DELETE /projects/:projectId`
- [x] `GET /tasks`, `GET /tasks/project/:projectId`, `POST /tasks`, `PUT/DELETE /tasks/:taskId`,
      `POST /tasks/comments/:taskId`, `POST /tasks/star/:taskId`
- [x] Activity logging on mutations; admin middleware (`role == "admin"`)

### Phase 5 — Chat (WebSocket + history)
- [x] `GET /chat/history/:roomId` (authenticated)
- [x] `WS /chat` (room `general`) and `WS /chat/:roomId`
- [x] Persist room + messages, broadcast to other clients in room, room registry cleanup

### Phase 6 — Uploads, CORS, static files, rate limiting
- [x] `POST /upload/avatar` (multipart, returns `{fileName, path}`)
- [x] Static `/uploads` served from shared upload dir
- [x] CORS for `http://localhost:5173` (GET/POST/PUT/PATCH/DELETE, credentials)
- [x] Rate limiting: global API limiter (10,000/10 min) + stricter `/auth` limiter (20/hour)
- [x] JSON body limit, 404 JSON handler, request tracing

### Phase 7 — Tests, docs, verification
- [x] Unit tests: JWT roundtrip/expiry/wrong secret, bcrypt cost + verify, upload
      sanitisation/validation/save, config, email validation, error mapping
- [x] Router tests (lazy pool, no live DB): 404 JSON, 401/403 auth, admin enforcement, CORS
      preflight, auth rate limiter 429
- [x] DB integration tests gated on `TEST_DATABASE_URL` (`tests/db_integration.rs`, `#[ignore]`):
      schema/seed idempotency, full API flows against Postgres, WebSocket broadcast + persistence
- [x] `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build`
- [x] `backend/rust/README.md` + `.env.example` + `backend/rust/.gitignore`
- [x] End-to-end smoke test against Postgres (docker compose): live server exercised with HTTP +
      WebSocket checks covering auth, lockout, verification, password reset, users, teams, projects,
      tasks, profile, activity, upload/static serving, chat and logout

## Progress Log

- 2026-12-21: Created TODO, locked phases and crate choices.
- 2026-12-21: Implemented all phases 0–6 (foundation, schema/seed, auth, users/profile/activity,
  teams/projects/tasks, chat/WebSocket, uploads/CORS/static/rate limiting) and wired the router in
  `src/lib.rs` + bootstrap in `src/main.rs`.
- 2026-12-21: Fixed sqlx 0.9 dynamic-SQL lint by switching column lists to `concat!`-friendly macros,
  enabled `jsonwebtoken` `rust_crypto` feature, aligned Axum path params (`/projects/{id}` for
  GET+DELETE to avoid route conflict).
- 2026-12-21: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo build` and
  `cargo test` pass (14 unit tests + 6 router tests; 1 DB integration test ignored pending Postgres).
- 2026-12-21: Added README, `.env.example`, `.gitignore`; updated TODO.
- 2026-12-21: Docker/Postgres became available. Created disposable `mydb_test` database, ran
  `tests/db_integration.rs` (schema/seed passed), then ran live-server smoke checks against the
  running binary: 33 core + 10 extended checks passed (including WebSocket chat and lockout).
  Observed the auth rate limiter returning 429 after 20 auth requests, as configured.
- 2026-12-21: Expanded `tests/db_integration.rs` with real-DB API flow and WebSocket tests
  (`tokio-tungstenite` dev-dep). All 3 ignored integration tests pass. Updated README/TODO.
