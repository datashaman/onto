# Refunds

See the [refund ontology](ontology.yaml) for the permissions and review rule.

## Walk through a refund offline

Run `onto demo --interactive` in a terminal. Type `submit`, `approve`, then `reconcile` to see how a lost response is resolved. Try `reject` instead of approving to see zero provider writes. This uses synthetic data and simulated roles, storage and provider responses. No network or credentials are needed.

Add `--output demo.html` for a self-contained browser report. Quit at a review or reconciliation prompt to inspect an unresolved example. The next run starts fresh.

## Refund a Stripe test charge

A shared action can send a USD refund to a Stripe sandbox. Start
with the [sandbox project and request example](../../docs/specs/execution.md#configure-a-sandbox).
Keep the source read-only. Onto records the provider decision separately from
local edits.

1. Drain old writers and back up the edit database. Start one upgraded instance
   to migrate existing approvals. Projects without refund actions need no
   provider credentials.
2. Use one dedicated Stripe sandbox. Set `ONTO_STRIPE_TEST_KEY` on the server
   with access to read charges and list, retrieve, create and cancel test
   refunds. Keep credentials out of YAML and agent sessions.
   Leave the account unchanged while a request is outstanding.
3. Set trusted `onto_dataset` and `onto_tenant` metadata on each test charge.
   Mirror the Stripe charge ID, captured cents, lowercase currency and refunded
   cents into the source. The sample uses this PostgreSQL table.

   ```sql
   CREATE TABLE charges (
     tenant_id text NOT NULL, id text PRIMARY KEY,
     amount bigint NOT NULL, currency text NOT NULL, refunded bigint NOT NULL
   );
   ```

4. Read the charge with `get`, preview with `preview_Refund`, then call
   `act_Refund` with a fresh retry key. Specify the requested cents in `amount`
   and use `currency: usd`. Above 50,000 cents, a separate finance reviewer
   must approve. Finance can require review below that threshold too.
5. Keep the returned `approval_id` and check `approval_status`. **Only
   `refunded` confirms a refund.** Refresh the source from Stripe before
   requesting another partial refund. Use `onto audit refunds north "$id"`
   to trace the request and provider reference.

If a reply is lost, retry the identical request. Never substitute a new key.
Finance can inspect outstanding requests using the same reviewer credentials
and terminal as for [shared edits](../../docs/shared-service.md#review-shared-corrections).

```sh
reviewer-token | onto approvals unsettled
reviewer-token | onto approvals show "$id"
reviewer-token | onto approvals reconcile "$id"
```

Reconciliation can send the original request again after a complete negative
lookup, subject to current authorization, the original deadline and a 23-hour
retry limit. An incomplete search, including a charge with more than 100
refunds, requires operator investigation. There is no background polling.
Leave uncertain requests reserved and investigate in the sandbox before
taking further action.

For a refund in `requires_action`, finance can run
`reviewer-token | onto approvals cancel "$id"` and confirm the ID. A completed
refund cannot be reversed by this command. Treat `failed`, `canceled`,
`rejected`, `expired` and `stale` as stop conditions.
