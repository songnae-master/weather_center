-- 월간 기상 리포트. 통계와 자동 초안은 measurements에서 계산하고, 여기에는 교사 코멘트와 게시 상태만 둔다.
CREATE TABLE reports (
    month        text        PRIMARY KEY CHECK (month ~ '^[0-9]{4}-[0-9]{2}$'),
    comment      text        NOT NULL DEFAULT '',
    status       text        NOT NULL CHECK (status IN ('draft', 'published')),
    published_at timestamptz,
    updated_by   bigint      REFERENCES teachers ON DELETE SET NULL,
    updated_at   timestamptz NOT NULL DEFAULT now()
);
