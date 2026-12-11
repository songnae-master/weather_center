-- 학생이 올린 하늘 사진(구름·밤하늘 등). 이미지는 서버가 JPEG 메타데이터 구간(APPn·COM)과
-- EOI 뒤 덧붙은 자료를 모두 지운 바이트만 둔다. settings에는 다음 촬영에 쓸 설정값만 있다
-- (셔터 속도·조리개·ISO·초점거리·노출 보정·플래시·화이트밸런스·촬영 시각). GPS·기종·일련번호는 받지 않는다.
CREATE TABLE photos (
    id         bigserial   PRIMARY KEY,
    class_id   bigint      NOT NULL REFERENCES classes ON DELETE CASCADE,
    group_no   smallint    NOT NULL,
    student_no smallint,
    kind       text        NOT NULL CHECK (kind IN ('cloud', 'night_sky', 'sky', 'other')),
    caption    text        NOT NULL DEFAULT '',
    settings   jsonb       NOT NULL,
    width      integer     NOT NULL,
    height     integer     NOT NULL,
    image      bytea       NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX photos_class ON photos (class_id, group_no, created_at);
