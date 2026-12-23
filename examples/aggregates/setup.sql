-- Disposable CRM database. The shared-service kit already provisions reader.
CREATE ROLE publisher LOGIN;
CREATE SCHEMA reporting;
CREATE TABLE reporting.feeds (
    scope text, feed_id int, venture_id int NOT NULL,
    feed_channel text NOT NULL, client_type text NOT NULL,
    PRIMARY KEY (scope, feed_id)
);
CREATE TABLE reporting.runs (
    scope text, feed_id int, day date, total_runs int NOT NULL, success_runs int NOT NULL,
    PRIMARY KEY (scope, feed_id, day)
);
INSERT INTO reporting.feeds VALUES
    ('north',1,11,'rss','internal'), ('north',2,11,'rss','internal'),
    ('north',3,12,'api','external'), ('south',1,11,'rss','internal');
INSERT INTO reporting.runs VALUES
    ('north',1,'2026-10-31',3,2), ('north',1,'2026-11-02',5,4),
    ('north',1,'2026-11-20',7,6), ('north',2,'2026-11-02',2,1),
    ('north',3,'2026-11-30',9,7), ('south',1,'2026-11-20',99,98);

CREATE VIEW reporting.daily_input AS
WITH bounds AS (
    SELECT nullif(current_setting('onto.refresh_month', true), '')::date AS month_start
)
SELECT scope, day, venture_id, feed_channel, client_type,
    count(*) FILTER (WHERE first_day) AS starts,
    sum(total_runs) AS total_runs, sum(success_runs) AS success_runs
FROM (
    SELECT runs.*, row_number() OVER (
        PARTITION BY scope,feed_id,date_trunc('month',day::timestamp) ORDER BY day
    ) = 1 AS first_day
    FROM reporting.runs CROSS JOIN bounds
    WHERE day >= coalesce(bounds.month_start, '-infinity'::date)
      AND day < coalesce(bounds.month_start + interval '1 month', 'infinity'::timestamp)
) r JOIN reporting.feeds USING (scope,feed_id)
GROUP BY scope,day,venture_id,feed_channel,client_type;

CREATE TABLE reporting.daily (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    scope text NOT NULL, day date NOT NULL, venture_id int NOT NULL,
    feed_channel text NOT NULL, client_type text NOT NULL,
    starts bigint NOT NULL, total_runs bigint NOT NULL, success_runs bigint NOT NULL,
    UNIQUE (scope,day,venture_id,feed_channel,client_type)
);
CREATE TABLE reporting.daily_publications (
    tenant text, month date CHECK (extract(day FROM month)=1),
    revision text, attempted_at timestamptz, failed boolean NOT NULL DEFAULT false,
    covered_at timestamptz, published_at timestamptz, records bigint, duration_ms bigint,
    PRIMARY KEY (tenant,month)
);
INSERT INTO reporting.daily_publications(tenant,month)
SELECT tenant, m::date FROM (VALUES ('north'),('south')) t(tenant)
CROSS JOIN generate_series(timestamp '2025-11-01',timestamp '2026-11-01',interval '1 month') m;
GRANT USAGE ON SCHEMA reporting TO reader,publisher;
GRANT SELECT ON reporting.daily, reporting.daily_publications TO reader,publisher;
GRANT SELECT ON reporting.daily_input TO publisher;
GRANT INSERT,UPDATE,DELETE ON reporting.daily TO publisher;
GRANT UPDATE ON reporting.daily_publications TO publisher;
