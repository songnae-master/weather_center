-- 교사 계정·세션, 수업과 학생 세션, 제출물, 감사 기록. 위협 모델은 docs/threat-model.md.
-- 세션 토큰은 SHA-256 해시만 저장한다.
CREATE TABLE teachers (
    id                 bigserial   PRIMARY KEY,
    email              text        NOT NULL UNIQUE,
    name               text        NOT NULL,
    password_hash      text        NOT NULL,
    role               text        NOT NULL CHECK (role IN ('admin', 'teacher')),
    must_change_pw     boolean     NOT NULL DEFAULT true,
    temp_pw_expires_at timestamptz,
    disabled           boolean     NOT NULL DEFAULT false,
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE sessions (
    token_hash bytea       PRIMARY KEY,
    teacher_id bigint      NOT NULL REFERENCES teachers ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX sessions_teacher ON sessions (teacher_id);

CREATE TABLE classes (
    id         bigserial   PRIMARY KEY,
    teacher_id bigint      NOT NULL REFERENCES teachers ON DELETE CASCADE,
    title      text        NOT NULL,
    kind       text        NOT NULL CHECK (kind IN ('freesem', 'club')),
    join_code  text        NOT NULL UNIQUE,
    active     boolean     NOT NULL DEFAULT true,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX classes_teacher ON classes (teacher_id);

CREATE TABLE student_sessions (
    token_hash bytea       PRIMARY KEY,
    class_id   bigint      NOT NULL REFERENCES classes ON DELETE CASCADE,
    group_no   smallint    NOT NULL CHECK (group_no BETWEEN 1 AND 8),
    student_no smallint    CHECK (student_no BETWEEN 1 AND 40),
    expires_at timestamptz NOT NULL
);
CREATE INDEX student_sessions_class ON student_sessions (class_id);

CREATE TABLE submissions (
    id         bigserial   PRIMARY KEY,
    class_id   bigint      NOT NULL REFERENCES classes ON DELETE CASCADE,
    activity   text        NOT NULL,
    group_no   smallint    NOT NULL,
    student_no smallint,
    payload    jsonb       NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX submissions_class ON submissions (class_id, created_at);

CREATE TABLE audit_log (
    id               bigserial   PRIMARY KEY,
    actor_teacher_id bigint      REFERENCES teachers ON DELETE SET NULL,
    action           text        NOT NULL,
    target           text        NOT NULL,
    at               timestamptz NOT NULL DEFAULT now()
);
