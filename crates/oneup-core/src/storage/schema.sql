CREATE TABLE IF NOT EXISTS managed_apps (
    id TEXT PRIMARY KEY, name TEXT NOT NULL, repo_owner TEXT NOT NULL, repo_name TEXT NOT NULL,
    install_mode TEXT NOT NULL, install_path TEXT NOT NULL, executable_path TEXT NOT NULL COLLATE NOCASE UNIQUE,
    asset_pattern TEXT, variant_rule TEXT, include_prerelease INTEGER NOT NULL,
    skipped_version TEXT, preserve_patterns TEXT NOT NULL, last_known_version TEXT,
    watch_json TEXT, confidence TEXT, evidence_json TEXT, verified INTEGER NOT NULL DEFAULT 1, created_at INTEGER DEFAULT (unixepoch()), updated_at INTEGER DEFAULT (unixepoch())
);
CREATE TABLE IF NOT EXISTS ignored_apps (identifier TEXT PRIMARY KEY COLLATE NOCASE);
CREATE TABLE IF NOT EXISTS app_settings (id INTEGER PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS etag_cache (
    repo_key TEXT PRIMARY KEY, etag TEXT NOT NULL, cached_release_json BLOB NOT NULL, updated_at INTEGER
);
CREATE TABLE IF NOT EXISTS github_checks (
    repo_key TEXT PRIMARY KEY, checked_at INTEGER, problem TEXT
);
CREATE TABLE IF NOT EXISTS github_public_web (
    repo_key TEXT PRIMARY KEY, enabled INTEGER NOT NULL, tag TEXT
);
CREATE TABLE IF NOT EXISTS github_limits (
    scope TEXT PRIMARY KEY, remaining INTEGER, total INTEGER, reset INTEGER,
    retry_at INTEGER, secondary INTEGER NOT NULL, strikes INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS update_history (
    id INTEGER PRIMARY KEY, app_id TEXT NOT NULL, from_version TEXT, to_version TEXT NOT NULL,
    asset_name TEXT, checksum_status TEXT, outcome TEXT NOT NULL, message TEXT,
    started_at INTEGER NOT NULL, finished_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS history_by_app ON update_history(app_id, id DESC);
-- Only verified updates are published. Pending snapshots live in the update job.
CREATE TABLE IF NOT EXISTS rollback_records (
    app_id TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state = 'ready'),
    manifest_json TEXT NOT NULL,
    prepared_json TEXT
);
CREATE TABLE IF NOT EXISTS github_public_evidence (repo_key TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS github_stale (repo_key TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS npm_cache (
    pkg_key TEXT PRIMARY KEY,
    version TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    checked_at INTEGER NOT NULL,
    problem TEXT
);
CREATE TABLE IF NOT EXISTS npm_rollbacks (
    app_id TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL,
    generation TEXT NOT NULL,
    npm_package TEXT NOT NULL,
    package_manager TEXT NOT NULL,
    from_version TEXT NOT NULL,
    to_version TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS skills (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    canonical_path TEXT NOT NULL COLLATE NOCASE UNIQUE,
    entries_json TEXT NOT NULL,
    source_json TEXT NOT NULL,
    local_fingerprint TEXT,
    baseline_fingerprint TEXT,
    baseline_files_json TEXT,
    skipped_ref TEXT,
    updated_at INTEGER DEFAULT (unixepoch())
);
CREATE TABLE IF NOT EXISTS skill_checks (
    skill_id TEXT PRIMARY KEY,
    checked_at INTEGER NOT NULL,
    status TEXT NOT NULL,
    remote_ref TEXT,
    remote_version TEXT,
    summary TEXT,
    changed_files_json TEXT,
    diff_preview TEXT,
    diff_truncated INTEGER NOT NULL DEFAULT 0,
    local_modified_json TEXT,
    error TEXT
);
CREATE TABLE IF NOT EXISTS skill_rollbacks (
    skill_id TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL,
    generation TEXT NOT NULL,
    from_ref TEXT,
    to_ref TEXT,
    snapshot_path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL
);
