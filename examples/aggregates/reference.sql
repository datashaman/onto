-- Run in PostgreSQL as a trusted operator.
SELECT CAST(date_trunc('month', day) AS DATE) AS month, client_type,
       count(DISTINCT feed_id) AS running_feeds, count(DISTINCT venture_id) AS active_brands,
       sum(CASE WHEN day >= DATE '2026-11-15' THEN total_runs ELSE 0 END) AS total_runs,
       sum(CASE WHEN day >= DATE '2026-11-15' THEN success_runs ELSE 0 END) AS success_runs
FROM reporting.runs JOIN reporting.feeds USING (scope, feed_id)
WHERE scope = 'north' AND day BETWEEN DATE '2025-11-01' AND DATE '2026-11-30'
  AND venture_id IN (11) AND feed_channel = 'rss'
GROUP BY 1,2 ORDER BY 1,2
