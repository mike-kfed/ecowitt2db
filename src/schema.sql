
CREATE TABLE IF NOT EXISTS outdoor (
    log_date timestamp without time zone NOT NULL,
    temperature smallint,
    humidity smallint,
    windspeed smallint,
    windgust smallint,
    winddir smallint,
    pressure smallint,
    rainrate smallint,
    solarradiation smallint,
    uv smallint,
    vpd smallint
)
PARTITION BY RANGE(log_date);

CREATE TABLE IF NOT EXISTS indoor (
    log_date timestamp without time zone NOT NULL,
    temperature smallint,
    humidity smallint
)
PARTITION BY RANGE(log_date);

CREATE TABLE IF NOT EXISTS battery (
    log_date timestamp without time zone NOT NULL primary key,
    is_ok boolean not null
);
