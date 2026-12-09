-- ZENTRA 원자료. values[] 한 줄이 한 행이다(오류 값 포함, 결측 판정은 읽는 쪽에서 한다).
CREATE TABLE measurements (
    device_id   text             NOT NULL,
    measured_at timestamptz      NOT NULL,
    measurement text             NOT NULL,
    port_num    integer          NOT NULL,
    value       double precision,
    unit        text,
    error_code  integer          NOT NULL DEFAULT 0,
    PRIMARY KEY (device_id, measured_at, measurement, port_num)
);
