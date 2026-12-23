-- Apply to a fresh example before its first publication.
CREATE TABLE reporting.daily_changes (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tenant text NOT NULL,
    month date NOT NULL CHECK (extract(day FROM month) = 1),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    venture_id int
);
CREATE INDEX ON reporting.daily_changes (tenant COLLATE "C", month);
GRANT SELECT, DELETE ON reporting.daily_changes TO publisher;

-- Start from selected feeds so the runs primary key can restrict work before ranking.
CREATE OR REPLACE VIEW reporting.daily_input AS
WITH bounds AS MATERIALIZED (
    SELECT nullif(current_setting('onto.refresh_month', true), '')::date AS month_start
)
SELECT f.scope, day, venture_id, feed_channel, client_type,
    count(*) FILTER (WHERE first_day) AS starts,
    sum(total_runs) AS total_runs, sum(success_runs) AS success_runs
FROM bounds CROSS JOIN reporting.feeds f
CROSS JOIN LATERAL (
    SELECT day, total_runs, success_runs, row_number() OVER (
        PARTITION BY date_trunc('month',day::timestamp) ORDER BY day
    ) = 1 AS first_day
    FROM reporting.runs
    WHERE scope = f.scope AND feed_id = f.feed_id
      AND day >= coalesce(month_start, '-infinity'::date)
      AND day < coalesce(month_start + interval '1 month', 'infinity'::timestamp)
) r
GROUP BY f.scope,day,venture_id,feed_channel,client_type;
