/// DDL mirroring `backend/express/src/db/schema.ts` (and its Drizzle migrations).
/// Every statement is idempotent so startup works against a fresh or already-provisioned database.
pub const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    email text PRIMARY KEY,
    password text NOT NULL,
    reset_password_token text,
    reset_password_expiry timestamp,
    failed_login_attempts integer NOT NULL DEFAULT 0,
    account_locked_until timestamp,
    is_verified boolean NOT NULL DEFAULT false,
    verification_token text UNIQUE,
    created_at timestamp NOT NULL DEFAULT now(),
    last_login timestamp,
    name text NOT NULL,
    avatar_url text,
    phone_number text,
    role text NOT NULL DEFAULT 'user',
    subscription_status text DEFAULT 'free',
    subscription_id text,
    customer_id text,
    mba_points integer DEFAULT 0,
    email_notifications boolean DEFAULT true,
    push_notifications boolean DEFAULT true
);

CREATE TABLE IF NOT EXISTS user_settings (
    user_email text PRIMARY KEY REFERENCES users(email) ON DELETE CASCADE,
    email_digest boolean DEFAULT true,
    task_reminders boolean DEFAULT true
);

CREATE TABLE IF NOT EXISTS sessions (
    session_id text PRIMARY KEY,
    email text NOT NULL REFERENCES users(email) ON DELETE CASCADE,
    created_at timestamp NOT NULL DEFAULT now(),
    expires_at timestamp NOT NULL
);

CREATE TABLE IF NOT EXISTS teams (
    team_id serial PRIMARY KEY,
    name text NOT NULL,
    created_at timestamp NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS team_members (
    team_id integer NOT NULL REFERENCES teams(team_id) ON DELETE CASCADE,
    email text NOT NULL REFERENCES users(email) ON DELETE CASCADE,
    PRIMARY KEY (email, team_id)
);

CREATE TABLE IF NOT EXISTS projects (
    project_id text PRIMARY KEY,
    name text NOT NULL,
    created_at timestamp NOT NULL DEFAULT now(),
    team_id integer NOT NULL REFERENCES teams(team_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS project_members (
    project_id text NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    email text NOT NULL REFERENCES users(email) ON DELETE CASCADE,
    PRIMARY KEY (email, project_id)
);

CREATE TABLE IF NOT EXISTS tasks (
    task_id text PRIMARY KEY,
    name text NOT NULL,
    description text NOT NULL,
    created_at timestamp NOT NULL DEFAULT now(),
    project_id text NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
    stars integer DEFAULT 0,
    finished boolean NOT NULL DEFAULT false,
    finished_by text REFERENCES users(email) ON DELETE NO ACTION
);

CREATE TABLE IF NOT EXISTS task_comments (
    comment_id text PRIMARY KEY,
    task_id text REFERENCES tasks(task_id) ON DELETE CASCADE,
    user_id text REFERENCES users(email) ON DELETE CASCADE,
    content varchar(255) NOT NULL,
    created_at timestamp NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS starred_tasks (
    user_id text REFERENCES users(email) ON DELETE CASCADE,
    task_id text REFERENCES tasks(task_id) ON DELETE CASCADE,
    created_at timestamp NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, task_id)
);

CREATE TABLE IF NOT EXISTS notifications (
    notification_id text PRIMARY KEY,
    type text NOT NULL,
    title text NOT NULL,
    content text NOT NULL,
    read boolean DEFAULT false,
    created_at timestamp NOT NULL DEFAULT now(),
    link text
);

CREATE TABLE IF NOT EXISTS user_notifications (
    user_id text NOT NULL REFERENCES users(email) ON DELETE CASCADE,
    notification_id text NOT NULL REFERENCES notifications(notification_id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, notification_id)
);

CREATE TABLE IF NOT EXISTS activity_history (
    history_id text PRIMARY KEY,
    user_id text REFERENCES users(email) ON DELETE CASCADE,
    description text NOT NULL,
    done_at timestamp NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS chat_rooms (
    room_id text PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS chat_messages (
    message_id serial PRIMARY KEY,
    room_id text REFERENCES chat_rooms(room_id) ON DELETE CASCADE,
    sender_id text REFERENCES users(email) ON DELETE NO ACTION,
    content text NOT NULL,
    created_at timestamp NOT NULL DEFAULT now(),
    read_by text REFERENCES users(email) ON DELETE NO ACTION
);
"#;
