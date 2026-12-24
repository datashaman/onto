-- Independently identify a feed's first run by looking for an earlier day.
-- Keep zero-start groups so the reference covers the complete daily grain.
CREATE VIEW reporting.daily_reference AS
SELECT r.scope, r.day, f.venture_id, f.feed_channel, f.client_type,
       count(*) FILTER (WHERE NOT EXISTS (
           SELECT FROM reporting.runs earlier
           WHERE earlier.scope = r.scope AND earlier.feed_id = r.feed_id
             AND earlier.day >= date_trunc('month', r.day::timestamp)
             AND earlier.day < r.day
       )) AS starts
FROM reporting.runs r JOIN reporting.feeds f USING (scope, feed_id)
GROUP BY r.scope, r.day, f.venture_id, f.feed_channel, f.client_type;
GRANT SELECT ON reporting.daily_reference TO publisher;
