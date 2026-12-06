CREATE TABLE sso_links (
        issuer      TEXT NOT NULL,
        subject     TEXT NOT NULL,
        user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        created     REAL NOT NULL,
        made        INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (issuer, subject)
    );
CREATE INDEX sso_links_user ON sso_links(user_id)
