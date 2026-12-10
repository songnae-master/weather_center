-- 기상 동아리 장비 점검 기록. 교사 계정으로 입력한다(학생 개인정보 없음).
CREATE TABLE equipment_checks (
    id         bigserial   PRIMARY KEY,
    teacher_id bigint      REFERENCES teachers ON DELETE SET NULL,
    checked_on date        NOT NULL,
    items      jsonb       NOT NULL,
    memo       text        NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX equipment_checks_on ON equipment_checks (checked_on);
